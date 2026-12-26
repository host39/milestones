//! A 100 Continue response proves the live HTTP handler has started reading the body.
//! Complete the request only after the access change has committed.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use milestones_api::LocalAttachments;
use milestones_api::helpers::serve::{Limits, serve};
use milestones_core::BoxError;
use milestones_database::{DbPool, operations::migrate};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::time::timeout;
use uuid::Uuid;

use crate::backups::merge::export;
use crate::backups::replace::preview;
use crate::resources::{Client, FIRST, sessions, sessions_with_storage};
use crate::sealed::{Device, files as stored, seal, storage};
use crate::sharing::{account, join};
use crate::tasks::{create_item, project};
use crate::{PASSWORD, data, login, projects, unauthorized};

struct Held {
    stream: BufReader<TcpStream>,
    last: u8,
}

impl Held {
    async fn start(
        address: SocketAddr,
        client: &Client<'_>,
        method: &str,
        path: &str,
        mime: &str,
        tag: Option<&str>,
        body: &[u8],
    ) -> Result<Self, BoxError> {
        let mut stream = BufReader::new(TcpStream::connect(address).await?);
        let conditional = tag
            .map(|value| format!("If-Match: {value}\r\n"))
            .unwrap_or_default();
        let headers = format!(
            "{method} {path} HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {}\r\n\
             Content-Type: {mime}\r\nContent-Length: {}\r\n{conditional}Expect: 100-continue\r\n\
             Connection: close\r\n\r\n",
            client.token,
            body.len(),
        );
        stream.write_all(headers.as_bytes()).await?;
        let mut line = String::new();
        timeout(Duration::from_secs(5), stream.read_line(&mut line)).await??;
        assert!(line.starts_with("HTTP/1.1 100 "), "{path}: {line}");
        line.clear();
        stream.read_line(&mut line).await?;
        assert_eq!(line, "\r\n");
        let (&last, prefix) = body.split_last().expect("nonempty fixture");
        stream.write_all(prefix).await?;
        Ok(Self { stream, last })
    }

    async fn finish(mut self, status: StatusCode) -> Result<(), BoxError> {
        self.stream.write_all(&[self.last]).await?;
        let mut response = String::new();
        timeout(Duration::from_secs(5), self.stream.read_line(&mut response)).await??;
        assert!(
            response.starts_with(&format!("HTTP/1.1 {} ", status.as_u16())),
            "{response}"
        );
        Ok(())
    }
}

async fn hold_edits(
    address: SocketAddr,
    client: &Client<'_>,
    task: &str,
) -> Result<[Held; 2], BoxError> {
    let update = Held::start(
        address,
        client,
        "PATCH",
        task,
        "application/json",
        Some(FIRST),
        br#"{"title":"Late edit"}"#,
    )
    .await?;
    let upload = Held::start(
        address, client, "POST", &format!("{task}/attachments"),
        "multipart/form-data; boundary=file", None,
        b"--file\r\nContent-Disposition: form-data; name=\"file\"; filename=\"late.txt\"\r\n\r\nlate\r\n--file--\r\n",
    ).await?;
    Ok([update, upload])
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn sign_out_while_waiting_for_the_owner_lock_cancels_the_write(
    pool: DbPool,
) -> Result<(), BoxError> {
    let (router, user, _) = sessions(pool.clone()).await;
    let caller = Client {
        router: &router,
        token: data(&user, "token"),
    };
    // Prime the FK row and then hold the lock between RSAuth verification and save.
    let path = project(&caller).await;
    let mut blocker = pool.begin().await?;
    let class = i32::from_be_bytes(*b"mown");
    sqlx::query("SELECT pg_advisory_xact_lock($1, hashtext($2::uuid::text))")
        .bind(class)
        .bind(Uuid::parse_str(account(&user))?)
        .execute(&mut *blocker)
        .await?;
    let write = caller.write("PATCH", &path, Some(FIRST), json!({"title":"Late edit"}));
    let sign_out = async {
        while !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT FROM pg_locks WHERE locktype='advisory'
             AND database=(SELECT oid FROM pg_database WHERE datname=current_database())
             AND classid::int=$1 AND NOT granted)",
        )
        .bind(class)
        .fetch_one(&mut *blocker)
        .await?
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let reply = caller
            .write("POST", "/api/auth/logout", None, Value::Null)
            .await;
        assert_eq!(reply.status, StatusCode::NO_CONTENT);
        blocker.rollback().await
    };
    let (reply, result) = tokio::join!(write, timeout(Duration::from_secs(5), sign_out));
    result??;
    unauthorized(&reply);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM write_sessions")
        .fetch_one(&pool)
        .await?;
    assert_eq!(count, 0);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn access_must_still_hold_when_the_body_arrives(pool: DbPool) -> Result<(), BoxError> {
    migrate::prepare(&pool, true).await?;
    let root = std::env::temp_dir().join(Uuid::now_v7().to_string());
    let storage = Arc::new(LocalAttachments::open(&root, pool.clone()).await?);
    let (router, user, admin) =
        sessions_with_storage(pool.clone(), Some((storage.clone(), 1024))).await;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let (stop, stopped) = oneshot::channel();
    let server = tokio::spawn(serve(listener, router.clone(), Limits::default(), async {
        let _ = stopped.await;
    }));

    let owner = Client {
        router: &router,
        token: data(&admin, "token"),
    };
    let editor = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let goal = projects::goal(&owner).await;
    let shared = projects::create(&owner, &goal).await;
    let (task, original) = create_item(
        &owner,
        &format!("{shared}/tasks"),
        FIRST,
        json!({"title":"Original"}),
    )
    .await;
    let goal_path = format!("/api/v1/goals/{goal}");
    for (target, method, body) in [
        (&shared, "DELETE", Value::Null),
        (&goal_path, "PATCH", json!({"role":"viewer"})),
    ] {
        join(&owner, &editor, target, "gardener", "editor").await;
        let edits = hold_edits(address, &editor, &task).await?;
        let member = format!("{target}/members/{}", account(&user));
        assert_eq!(
            owner.write(method, &member, None, body).await.status,
            StatusCode::NO_CONTENT
        );
        let [update, upload] = edits;
        // The whole update runs after its body arrived, so a removed person finds no task.
        let refused = if method == "DELETE" {
            StatusCode::NOT_FOUND
        } else {
            StatusCode::FORBIDDEN
        };
        update.finish(refused).await?;
        upload.finish(StatusCode::FORBIDDEN).await?;
    }
    join(&owner, &editor, &shared, "gardener", "editor").await;
    project(&editor).await;
    let archive = export(&pool, &storage, &editor, json!({})).await?;
    let keep = project(&editor).await;
    let preview = preview(&editor, &archive).await;
    let confirmed = format!("\"REPLACE-{preview}\"");
    for action in ["logout", "revoke-others", "disable"] {
        let session = login(&router, "gardener", PASSWORD).await;
        let caller = Client {
            router: &router,
            token: data(&session, "token"),
        };
        let edits = hold_edits(address, &caller, &task).await?;
        let replace = Held::start(
            address,
            &caller,
            "POST",
            "/api/v1/backups/replace",
            "application/zip",
            Some(&confirmed),
            &archive,
        )
        .await?;
        if action == "disable" {
            let path = format!("/api/admin/users/{}", account(&user));
            let reply = owner
                .write("PATCH", &path, None, json!({"disabled":true}))
                .await;
            assert_eq!(reply.status, StatusCode::OK);
        } else if action == "revoke-others" {
            let reply = editor
                .write(
                    "POST",
                    "/api/auth/sessions/revoke-others",
                    None,
                    Value::Null,
                )
                .await;
            assert_eq!(reply.status, StatusCode::NO_CONTENT);
        } else {
            let reply = caller
                .write("POST", "/api/auth/logout", None, Value::Null)
                .await;
            assert_eq!(reply.status, StatusCode::NO_CONTENT);
        }
        replace.finish(StatusCode::UNAUTHORIZED).await?;
        for edit in edits {
            edit.finish(StatusCode::UNAUTHORIZED).await?;
        }
        let retained: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT FROM records WHERE id = $1 AND deleted_at IS NULL)",
        )
        .bind(Uuid::parse_str(keep.rsplit('/').next().unwrap())?)
        .fetch_one(&pool)
        .await?;
        assert!(retained);
    }
    assert_eq!(owner.get(&task).await.body, original);
    assert_eq!(
        owner.get(&format!("{task}/attachments")).await.body["total"],
        0
    );
    stop.send(()).expect("server still running");
    server.await??;
    storage.reconcile().await?;
    tokio::fs::remove_dir_all(&root).await?;
    Ok(())
}

/// Records and files of encrypted accounts can be larger than what the guard of RSAuth reads.
#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn large_sealed_bodies_need_a_session_when_they_end(pool: DbPool) -> Result<(), BoxError> {
    let (folder, storage) = storage(&pool).await;
    let files = Some((storage, 1 << 24));
    let (router, user, _) = sessions_with_storage(pool.clone(), files).await;
    let owner = Device::new(&router, &user).await;
    owner.turn_on().await;
    let space = account(&user);
    let file = owner
        .observed(&format!("/api/v1/sealed/spaces/{space}/files"))
        .await;
    let mut large = b"RSF1".to_vec();
    large.resize(3 << 20, 7);
    owner.upload(&file, &large).await;

    let change = async |id: Uuid| {
        let text = "a".repeat(750_000);
        let changes: Vec<_> = (0..3)
            .map(|part| {
                let id = if part == 0 { id } else { Uuid::now_v7() };
                let id = id.to_string();
                json!({"spaceId":space,"kind":"goal","id":id,"version":1,"fileId":null,
                    "content":seal(&owner.keys, space, "goal", &id, 1, &json!(text))})
            })
            .collect();
        json!(changes)
    };
    let saved = owner.save(change(Uuid::now_v7()).await).await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let (stop, stopped) = oneshot::channel();
    let server = tokio::spawn(serve(listener, router.clone(), Limits::default(), async {
        let _ = stopped.await;
    }));
    let count =
        || sqlx::query_scalar::<_, i64>("SELECT count(*) FROM sealed_records").fetch_one(&pool);
    let before = (count().await?, stored(&folder).len());
    let session = login(&router, "gardener", PASSWORD).await;
    let ended = Client {
        router: &router,
        token: data(&session, "token"),
    };
    let history = owner.history().await;
    let mut late = change(Uuid::now_v7()).await;
    for change in late.as_array_mut().expect("changes") {
        change["history"] = history.clone();
    }
    let late = json!({ "changes": late }).to_string();
    let binary = "application/octet-stream";
    let (json, changes) = ("application/json", "/api/v1/sealed/changes");
    let held = [
        Held::start(address, &ended, "POST", &file, binary, None, &large).await?,
        Held::start(
            address,
            &ended,
            "POST",
            changes,
            json,
            None,
            late.as_bytes(),
        )
        .await?,
    ];
    let logout = ended
        .write("POST", "/api/auth/logout", None, Value::Null)
        .await;
    assert_eq!(logout.status, StatusCode::NO_CONTENT);
    for request in held {
        request.finish(StatusCode::UNAUTHORIZED).await?;
    }
    assert_eq!((count().await?, stored(&folder).len()), before);
    stop.send(()).expect("server still running");
    server.await??;
    tokio::fs::remove_dir_all(&folder).await?;
    Ok(())
}
