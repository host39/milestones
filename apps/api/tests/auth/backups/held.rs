//! A 100 Continue response proves the live HTTP handler has started reading the body.
//! Complete the request only after the access change has committed.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use milestones_api::helpers::serve::{Limits, serve};
use milestones_core::BoxError;
use milestones_database::DbPool;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::time::timeout;
use uuid::Uuid;

use crate::encrypted::{ask, create, line, me, titles};
use crate::resources::{Client, raw_sessions, raw_sessions_with_storage};
use crate::sealed::{Device, files as stored, open, seal, seal_file, storage};
use crate::sharing::account;
use crate::{PASSWORD, data, login, unauthorized};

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
    file_path: &str,
    update_body: &[u8],
) -> Result<[Held; 2], BoxError> {
    let update = Held::start(
        address,
        client,
        "POST",
        "/api/v1/sealed/changes",
        "application/json",
        None,
        update_body,
    )
    .await?;
    let key = rsauth::vault::Keys::generate(&mut rsauth::vault::OsRandom);
    let sealed = seal_file(&key, &Uuid::now_v7().to_string(), b"private attachment");
    let upload = Held::start(
        address,
        client,
        "POST",
        file_path,
        "application/octet-stream",
        None,
        &sealed,
    )
    .await?;
    Ok([update, upload])
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn signing_out_while_a_sealed_write_waits_for_the_session_cancels_the_write(
    pool: DbPool,
) -> Result<(), BoxError> {
    let (router, user, _) = raw_sessions(pool.clone()).await;
    let device = Device::new(&router, &user).await;
    let owner = device.account.parse::<Uuid>()?;
    let mut blocker = pool.begin().await?;
    let (session, blocking_pid): (Uuid, i32) = sqlx::query_as(
        "SELECT id, pg_backend_pid() FROM auth.sessions WHERE user_id=$1 FOR UPDATE",
    )
    .bind(owner)
    .fetch_one(&mut *blocker)
    .await?;
    let id = Uuid::now_v7().to_string();
    let body = json!({"changes":[{"spaceId":owner,"history":device.history().await,"kind":"goal",
        "id":id,"version":1,"content":seal(&device.keys,&device.account,"goal",&id,1,&json!({})),
        "fileId":null}]});
    let write = device
        .client
        .write("POST", "/api/v1/sealed/restore", None, body);
    let sign_out = async {
        // The first write locks the provider session through the foreign key. Observe
        // that INSERT from a fresh query so PostgreSQL cannot reuse the blocker's snapshot.
        while !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT FROM pg_stat_activity WHERE datname=current_database()
             AND query LIKE 'INSERT INTO write_sessions %' AND $1 = ANY(pg_blocking_pids(pid)))",
        )
        .bind(blocking_pid)
        .fetch_one(&pool)
        .await?
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // Revoke the fixture session while the writer is queued behind the authoritative row.
        let revoked = sqlx::query("DELETE FROM auth.sessions WHERE id=$1")
            .bind(session)
            .execute(&mut *blocker)
            .await?;
        assert_eq!(revoked.rows_affected(), 1);
        blocker.commit().await
    };
    let (reply, result) = tokio::join!(write, timeout(Duration::from_secs(5), sign_out));
    result??;
    unauthorized(&reply);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM sealed_records WHERE space_id=$1")
        .bind(owner)
        .fetch_one(&pool)
        .await?;
    assert_eq!(count, 0);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn access_must_still_hold_when_the_body_arrives(pool: DbPool) -> Result<(), BoxError> {
    let (root, storage) = storage(&pool).await;
    let (router, user, admin) =
        raw_sessions_with_storage(pool.clone(), Some((Arc::clone(&storage), 1 << 20))).await;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let (stop, stopped) = oneshot::channel();
    let server = tokio::spawn(serve(listener, router.clone(), Limits::default(), async {
        let _ = stopped.await;
    }));

    let owner_wire = line(&router, &admin, false);
    let editor_wire = line(&router, &user, false);
    let [(owner, _), (editor, _)] =
        crate::encrypted::lies::friends([&owner_wire, &editor_wire], [&admin, &user]).await;
    let (project, tasks) = crate::encrypted::lies::project(&owner, "Shared", "Original").await;
    let project_path = format!("/api/v1/projects/{project}");
    let member = format!("{project_path}/members/{}", me(&user).id);
    let editor_http = Client {
        router: &router,
        token: data(&user, "token"),
    };

    for method in ["DELETE", "PATCH"] {
        crate::encrypted::lies::share(&owner, project, "gardener", &editor).await;
        owner.sync().await.expect("share sent");
        editor.sync().await.expect("editor opens it");
        let (file_path, update) =
            prepared_edit(&pool, &editor_http, &editor, &user, project).await?;
        let edits = hold_edits(address, &editor_http, &file_path, &update).await?;
        let body = if method == "PATCH" {
            json!({"role":"viewer"})
        } else {
            Value::Null
        };
        ask(&owner, method, &member, "", body).await;
        let [update, upload] = edits;
        let refused = if method == "DELETE" {
            StatusCode::NOT_FOUND
        } else {
            StatusCode::FORBIDDEN
        };
        update.finish(refused).await?;
        upload.finish(StatusCode::FORBIDDEN).await?;
    }
    ask(&owner, "PATCH", &member, "", json!({"role":"editor"})).await;
    editor.sync().await.expect("editor permissions again");
    let keep = create(
        &editor,
        "/api/v1/projects",
        json!({"title":"Unchanged private work"}),
    )
    .await;
    let (file_path, update) = prepared_edit(&pool, &editor_http, &editor, &user, project).await?;
    let private_history = editor_http.get("/api/v1/sealed/spaces").await.body["data"]["spaces"]
        .as_array()
        .expect("spaces")
        .iter()
        .find(|space| space["id"] == json!(me(&user).id))
        .expect("private space")["history"]
        .clone();
    let backup_id = Uuid::now_v7().to_string();
    let account = account(&user);
    let restore = json!({"changes":[{"spaceId":account,"history":private_history,"kind":"goal",
        "id":backup_id,"version":1,"content":seal(&editor.keys().await,account,"goal",&backup_id,1,&json!({})),
        "fileId":null}]}).to_string();
    let admin_http = Client {
        router: &router,
        token: data(&admin, "token"),
    };
    for action in ["logout", "revoke-others", "disable"] {
        let session = login(&router, "gardener", PASSWORD).await;
        let caller = Client {
            router: &router,
            token: data(&session, "token"),
        };
        let edits = hold_edits(address, &caller, &file_path, &update).await?;
        let held = Held::start(
            address,
            &caller,
            "POST",
            "/api/v1/sealed/restore",
            "application/json",
            None,
            restore.as_bytes(),
        )
        .await?;
        match action {
            "disable" => {
                let path = format!("/api/admin/users/{account}");
                let reply = admin_http
                    .write("PATCH", &path, None, json!({"disabled":true}))
                    .await;
                assert_eq!(reply.status, StatusCode::OK);
            }
            "revoke-others" => {
                let reply = editor_http
                    .write(
                        "POST",
                        "/api/auth/sessions/revoke-others",
                        None,
                        Value::Null,
                    )
                    .await;
                assert_eq!(reply.status, StatusCode::NO_CONTENT);
            }
            _ => {
                let reply = caller
                    .write("POST", "/api/auth/logout", None, Value::Null)
                    .await;
                assert_eq!(reply.status, StatusCode::NO_CONTENT);
            }
        }
        held.finish(StatusCode::UNAUTHORIZED).await?;
        for edit in edits {
            edit.finish(StatusCode::UNAUTHORIZED).await?;
        }
        let retained: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT FROM sealed_records WHERE id=$1 AND NOT removed)",
        )
        .bind(Uuid::parse_str(&keep)?)
        .fetch_one(&pool)
        .await?;
        assert!(retained);
    }
    owner.sync().await.expect("read original work");
    assert_eq!(titles(&owner, &tasks).await, ["Original"]);
    let staged: i64 = sqlx::query_scalar("SELECT count(*) FROM sealed_files")
        .fetch_one(&pool)
        .await?;
    assert_eq!(staged, 0);
    stop.send(()).expect("server still running");
    server.await??;
    storage.reconcile().await?;
    tokio::fs::remove_dir_all(&root).await?;
    Ok(())
}

async fn prepared_edit(
    pool: &DbPool,
    client: &Client<'_>,
    editor: &milestones_client::Engine<crate::encrypted::Line>,
    session: &Value,
    target: Uuid,
) -> Result<(String, Vec<u8>), BoxError> {
    let group = crate::encrypted::lies::space_of(pool, target).await;
    let spaces = client.get("/api/v1/sealed/spaces").await.body;
    let rows = spaces["data"]["spaces"].as_array().expect("spaces");
    let info = rows
        .iter()
        .find(|space| space["id"] == json!(group))
        .expect("shared space");
    let private = rows
        .iter()
        .find(|space| space["id"] == json!(me(session).id))
        .expect("private space");
    let sharing = client.get("/api/auth/sharing").await.body["data"].clone();
    let sharing: rsauth::vault::Sharing = serde_json::from_value(sharing)?;
    let access = editor.vault().await.expect("editor vault").access();
    let keys = editor.keys().await;
    let (identity, mut trust) = sharing.open(&keys, account(session), 0, access)?;
    let caller = rsauth::vault::Caller {
        identity: &identity,
        keys: &keys,
        access,
    };
    let mut ring = rsauth::vault::KeyRing::new();
    ring.begin(access, &trust);
    let state = client
        .get(&format!("/api/auth/sharing/groups/{group}"))
        .await
        .body["data"]
        .clone();
    let group_id = group.to_string();
    let refused = ring.retry(
        caller,
        &mut trust,
        vec![(group_id.clone(), Some(serde_json::from_value(state)?))],
    )?;
    assert!(refused.is_empty(), "{refused:?}");
    let key = ring
        .group(&group_id)
        .expect("editor can open the shared group");
    let records = client
        .get(&format!("/api/v1/sealed/spaces/{group}/records?after=0"))
        .await
        .body;
    let task = records["items"]
        .as_array()
        .expect("records")
        .iter()
        .find(|row| row["kind"] == "work" && row["removed"] == false)
        .expect("work record");
    let id = task["id"].as_str().expect("work ID");
    let version = task["version"].as_i64().expect("work version") + 1;
    let original = open(key.keys(), &group.to_string(), task).expect("original sealed work");
    let edited: Value =
        serde_json::from_str(&original.to_string().replace("Original", "Late edit"))?;
    let body = json!({"changes":[{"spaceId":group,"history":info["history"],"expectedSeq":info["seq"],
        "id":id,"version":version,"kind":"work","fileId":null,
        "content":seal(key.keys(),&group.to_string(),"work",id,version,&edited)}]});
    let file = format!(
        "/api/v1/sealed/spaces/{group}/files?accountHistory={}",
        private["history"].as_str().expect("history")
    );
    Ok((file, serde_json::to_vec(&body)?))
}

/// Records and files of encrypted accounts can be larger than what the guard of RSAuth reads.
#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn large_sealed_bodies_need_a_session_when_they_end(pool: DbPool) -> Result<(), BoxError> {
    let (folder, storage) = storage(&pool).await;
    let files = Some((storage, 1 << 24));
    let (router, user, _) = raw_sessions_with_storage(pool.clone(), files).await;
    let owner = Device::new(&router, &user).await;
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
