//! Measure a large hosted read and reject an oversized snapshot using real device writes.

use std::io::Write;
use std::ops::Range;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use milestones_client::Engine;
use milestones_core::{BoxError, ProjectFields};
use milestones_database::{DbPool, operations::migrate};
use rsauth::ports::{RandomTokens, TokenIssuer};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::encrypted::{Line, line, me};
use crate::mcp::{MCP, connection, message, rpc, settings, tokens};
use crate::resources::Client;
use crate::{app, data, register};

async fn projects(engine: &Engine<Line>, indices: Range<usize>) -> Result<(), BoxError> {
    let owner = engine.account();
    let service = &engine.services().projects;
    let readme = "Private benchmark text. ".repeat(2600);
    // One atomic device write per size avoids repeatedly syncing the growing fixture.
    engine
        .change(async || {
            for index in indices.clone() {
                let fields = ProjectFields {
                    title: format!("Benchmark {index}"),
                    readme: readme.clone(),
                    ..Default::default()
                };
                if let Err(error) = service
                    .create(owner, None, milestones_core::clock::now(), None, fields)
                    .await
                {
                    return (Err(error), false);
                }
            }
            (Ok(()), true)
        })
        .await??;
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn hosted_opening_reads_a_large_account_then_enforces_the_snapshot_limit(
    pool: DbPool,
) -> Result<(), BoxError> {
    migrate::prepare(&pool, true).await?;
    let setup = RandomTokens.issue().0;
    let auth = tokens(&pool, setup.expose(), true).await;
    let app = app(pool.clone(), &auth);
    let account = register(&app, "root", Some(setup.expose())).await;
    let client = Client {
        router: &app,
        token: data(&account, "token"),
    };
    let engine = Engine::connect(line(&app, &account, false), me(&account), None, None).await?;
    let sample = engine
        .change(async || {
            let result = engine
                .services()
                .projects
                .create(
                    engine.account(),
                    None,
                    milestones_core::clock::now(),
                    None,
                    ProjectFields {
                        title: "Known project".into(),
                        ..Default::default()
                    },
                )
                .await
                .map(|row| row.id());
            let keep = result.is_ok();
            (result, keep)
        })
        .await??;
    assert_eq!(
        settings(
            &client,
            json!({"enabled":true, "allowDestructive":false, "projectIds":null})
        )
        .await
        .status,
        StatusCode::OK,
    );
    let (token, _) = connection(&client, "Benchmark reader", false, false, None).await;
    // Leave room under the runtime deadline when CI runs several debug cases together.
    const LARGE: usize = 112;
    const MIB: i64 = 1024 * 1024;
    projects(&engine, 0..LARGE).await?;
    let bytes = |owner: Uuid| {
        sqlx::query_scalar::<_, i64>(
            "SELECT COALESCE(SUM(octet_length(r.sealed)),0)
             FROM sealed_records r JOIN sealed_spaces s ON s.id=r.space_id
             WHERE s.owner_id=$1",
        )
        .bind(owner)
        .fetch_one(&pool)
    };
    let sealed_bytes = bytes(engine.account()).await?;
    assert!(
        (8 * MIB..=12 * MIB).contains(&sealed_bytes),
        "{sealed_bytes}"
    );

    let read = || {
        rpc(
            &app,
            Some(&token),
            MCP,
            message(
                "tools/call",
                json!({"name":"get_project", "arguments":{"projectId":sample}}),
            ),
            &[],
        )
    };
    // VmHWM can already reflect fixture creation. Sample the process only for
    // this call and run the benchmark on its own for comparable measurements.
    let (stop, watch) = mpsc::channel();
    let sampler = std::thread::spawn(move || peak_rss(watch));
    let before = rss();
    let start = Instant::now();
    let opened = read().await;
    let elapsed = start.elapsed();
    drop(stop);
    let after = rss();
    let peak = sampler.join().expect("RSS sampler").max(before).max(after);
    let growth = peak
        .zip(before)
        .map(|(peak, before)| peak.saturating_sub(before));
    writeln!(
        std::io::stderr(),
        "Hosted read of {sealed_bytes} sealed bytes in {elapsed:?}. Process RSS in KiB before {before:?}, sampled peak {peak:?}, growth {growth:?}, after {after:?}"
    )?;
    assert_eq!(opened.status, StatusCode::OK, "{}", opened.body);
    assert_eq!(
        opened.body["result"]["isError"], false,
        "hosted read after {elapsed:?}: {}",
        opened.body
    );
    let text = opened.body["result"]["content"][0]["text"]
        .as_str()
        .ok_or_else(|| format!("missing project response: {}", opened.body))?;
    let result: Value = serde_json::from_str(text)?;
    assert_eq!(result["title"], "Known project");

    projects(&engine, LARGE..400).await?;
    let oversized = bytes(engine.account()).await?;
    assert!(oversized > 32 * MIB, "{oversized}");
    let start = Instant::now();
    let refused = read().await;
    writeln!(
        std::io::stderr(),
        "Hosted refusal of {oversized} sealed bytes in {:?}",
        start.elapsed()
    )?;
    assert_eq!(refused.status, StatusCode::OK, "{}", refused.body);
    assert_eq!(refused.body["error"]["code"], -32000, "{}", refused.body);
    assert_eq!(
        refused.body["error"]["message"],
        "This account is too large to open on the server. Open it on a device.",
        "{}",
        refused.body
    );
    Ok(())
}

fn peak_rss(stop: Receiver<()>) -> Option<u64> {
    let mut peak = rss()?;
    while matches!(
        stop.recv_timeout(Duration::from_millis(10)),
        Err(RecvTimeoutError::Timeout)
    ) {
        peak = peak.max(rss().unwrap_or(peak));
    }
    Some(peak)
}

fn rss() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    status.lines().find_map(|line| {
        line.strip_prefix("VmRSS:")?
            .split_whitespace()
            .next()?
            .parse()
            .ok()
    })
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn provider_key_changes_and_record_writes_exclude_each_other(
    pool: DbPool,
) -> Result<(), BoxError> {
    use milestones_database::repositories::KeyWrites;

    migrate::prepare(&pool, true).await?;
    let setup = RandomTokens.issue().0;
    let auth = tokens(&pool, setup.expose(), false).await;
    let app = app(pool.clone(), &auth);
    let account = register(&app, "root", Some(setup.expose())).await;
    let device = Engine::connect(line(&app, &account, false), me(&account), None, None).await?;
    let client = Client {
        router: &app,
        token: data(&account, "token"),
    };
    let gate = KeyWrites::new(&pool);
    let writing = gate.lock([device.account()], false).await?;
    let held = client
        .write("POST", "/api/auth/vault/start-over", None, json!({}))
        .await;
    assert_eq!(held.body["code"], "ENCRYPTION_BUSY");
    writing.release().await?;
    let invalid = client
        .write("POST", "/api/auth/vault/start-over", None, json!({}))
        .await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST, "{}", invalid.body);

    let changing = gate.lock([device.account()], true).await?;
    let refused = projects(&device, 0..10)
        .await
        .expect_err("vault change excludes record writes");
    assert_eq!(
        refused
            .downcast_ref::<milestones_client::Fault>()
            .expect("write failure")
            .code(),
        "ENCRYPTION_BUSY"
    );
    changing.release().await?;
    projects(&device, 0..10).await?;
    Ok(())
}
