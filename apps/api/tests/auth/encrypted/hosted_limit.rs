//! Exercise hosted opening near the snapshot limit using real device writes.

use std::time::Instant;

use axum::http::StatusCode;
use milestones_client::Engine;
use milestones_core::{BoxError, ProjectFields};
use milestones_database::{DbPool, operations::migrate};
use rsauth::ports::{RandomTokens, TokenIssuer};
use serde_json::json;
use uuid::Uuid;

use crate::encrypted::{Line, line, me};
use crate::mcp::{MCP, call, connection, message, rpc, settings, tokens};
use crate::resources::Client;
use crate::{app, data, register};

async fn projects(engine: &Engine<Line>, start: usize, batches: usize) -> Result<(), BoxError> {
    let owner = engine.account();
    let service = &engine.services().projects;
    let readme = "Private benchmark text. ".repeat(2600);
    for batch in start..start + batches {
        let result = engine
            .change(async || {
                for index in 0..10 {
                    let fields = ProjectFields {
                        title: format!("Benchmark {batch}/{index}"),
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
            .await?;
        result?;
    }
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
    projects(&engine, 0, 30).await?;
    let bytes =
        |owner: Uuid| {
            sqlx::query_scalar::<_, i64>(
        "SELECT coalesce(sum(octet_length(sealed)),0) FROM sealed_records WHERE space_id=$1"
    ).bind(owner).fetch_one(&pool)
        };
    let sealed_bytes = bytes(engine.account()).await?;
    assert!(
        (22_000_000..28_000_000).contains(&sealed_bytes),
        "{sealed_bytes}"
    );

    let before = memory();
    let start = Instant::now();
    let result = call(&app, &token, "get_project", json!({"projectId":sample}))
        .await
        .expect("hosted read");
    let elapsed = start.elapsed();
    let after = memory();
    assert_eq!(result["title"], "Known project");
    eprintln!(
        "Hosted read of {sealed_bytes} sealed bytes in {elapsed:?}; process memory before {before:?}, after {after:?} (VmRSS and VmHWM in KiB)"
    );

    projects(&engine, 30, 13).await?;
    assert!(bytes(engine.account()).await? > 32 * 1024 * 1024);
    let result = rpc(
        &app,
        Some(&token),
        MCP,
        message(
            "tools/call",
            json!({
                "name":"get_project", "arguments":{"projectId":sample}
            }),
        ),
        &[],
    )
    .await;
    assert_eq!(result.status, StatusCode::OK);
    let error = result.body["error"]["message"]
        .as_str()
        .expect("bounded refusal");
    assert!(error.contains("too large to open on the server"), "{error}");
    Ok(())
}

fn memory() -> Option<(u64, u64)> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let read = |key| {
        status.lines().find_map(|line| {
            line.strip_prefix(key)?
                .split_whitespace()
                .next()?
                .parse()
                .ok()
        })
    };
    Some((read("VmRSS:")?, read("VmHWM:")?))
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
    drop(writing);
    let invalid = client
        .write("POST", "/api/auth/vault/start-over", None, json!({}))
        .await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST, "{}", invalid.body);

    let changing = gate.lock([device.account()], true).await?;
    let refused = projects(&device, 0, 1)
        .await
        .expect_err("vault change excludes record writes");
    assert_eq!(
        refused
            .downcast_ref::<milestones_client::Fault>()
            .expect("write failure")
            .code(),
        "ENCRYPTION_BUSY"
    );
    drop(changing);
    projects(&device, 0, 1).await?;
    Ok(())
}
