//! Exercise the real PostgreSQL limits and HTTP cancellation, outside the device replay suite.

use std::time::Duration;

use axum::http::StatusCode;
use milestones_api::helpers::serve::{Limits, serve};
use milestones_core::BoxError;
use milestones_database::DbPool;
use serde_json::json;
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::time::timeout;
use uuid::Uuid;

use crate::data;
use crate::moves::{label, project_id};
use crate::resources::{Client, sessions};
use crate::tasks::project;

const TASKS: &str = "WITH tasks AS (
    INSERT INTO records (owner_id, id, kind, created_at, updated_at)
    SELECT p.owner_id, uuidv7(), 'task', 1, 1 FROM projects p CROSS JOIN generate_series(1, $2::int)
    WHERE p.id=$1 RETURNING owner_id, id
)
INSERT INTO work_items (owner_id, project_id, id, kind, title, title_key)
SELECT owner_id, $1, id, 'task', 'Plant', 'plant' FROM tasks";

const LINKS: &str = "WITH links AS MATERIALIZED (
    SELECT uuidv7() AS id, w.owner_id, w.id AS task, l.id AS label FROM work_items w
    JOIN labels l USING (owner_id, project_id) WHERE w.project_id=$1
), inserted AS (
    INSERT INTO records (owner_id, id, kind, created_at, updated_at)
    SELECT owner_id, id, 'label_assignment', 1, 1 FROM links RETURNING id
)
INSERT INTO label_assignments (owner_id, id, project_id, work_id, work_kind, label_id)
SELECT owner_id, id, $1, task, 'task', label FROM links JOIN inserted USING (id)";

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn five_hundred_tasks_with_four_labels_finish_within_the_http_deadline(
    pool: DbPool,
) -> Result<(), BoxError> {
    let (router, user, _) = sessions(pool.clone()).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let source = project(&owner).await;
    let id = Uuid::parse_str(project_id(&source))?;
    for name in ["North", "East", "South", "West"] {
        label(&owner, Some(project_id(&source)), name).await;
    }
    sqlx::query(TASKS)
        .bind(id)
        .bind(500_i32)
        .execute(&pool)
        .await?;
    sqlx::query(LINKS).bind(id).execute(&pool).await?;
    let action = format!("{source}/copy");
    let payload = json!({"title":"Orchard","includeTasks":true});
    let copied = timeout(
        Duration::from_secs(30),
        owner.write("POST", &action, None, payload.clone()),
    )
    .await?;
    assert_eq!(copied.status, StatusCode::CREATED, "{}", copied.body);
    let target = Uuid::parse_str(data(&copied.body, "id"))?;
    let counts: (i64, i64, i64) = sqlx::query_as(
        "SELECT count(DISTINCT w.id), count(a.id), count(DISTINCT l.id)
         FROM work_items w LEFT JOIN label_assignments a ON a.work_id=w.id
         LEFT JOIN labels l ON l.id=a.label_id AND l.project_id=w.project_id WHERE w.project_id=$1",
    )
    .bind(target)
    .fetch_one(&pool)
    .await?;
    assert_eq!(counts, (500, 2000, 4));
    sqlx::query(TASKS)
        .bind(id)
        .bind(1_i32)
        .execute(&pool)
        .await?;
    let refused = owner.write("POST", &action, None, payload).await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(refused.body["code"], "COPY_LIMIT");
    assert_eq!(owner.get("/api/v1/projects").await.body["total"], 2);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn closing_the_connection_mid_copy_leaves_no_partial_project(
    pool: DbPool,
) -> Result<(), BoxError> {
    let (router, user, _) = sessions(pool.clone()).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let source = project(&owner).await;
    let id = Uuid::parse_str(project_id(&source))?;
    sqlx::query(TASKS)
        .bind(id)
        .bind(10_i32)
        .execute(&pool)
        .await?;
    let before: i64 = sqlx::query_scalar("SELECT count(*) FROM records")
        .fetch_one(&pool)
        .await?;
    sqlx::query(
        "CREATE FUNCTION pause_copy() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN PERFORM pg_advisory_xact_lock(282, 1); RETURN NULL; END $$",
    )
    .execute(&pool)
    .await?;
    sqlx::query(
        "CREATE TRIGGER pause_copy AFTER INSERT ON work_items FOR EACH STATEMENT EXECUTE FUNCTION pause_copy()",
    ).execute(&pool).await?;
    let mut blocker = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(282, 1)")
        .execute(&mut *blocker)
        .await?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let (stop, stopped) = oneshot::channel();
    let server = tokio::spawn(serve(listener, router.clone(), Limits::default(), async {
        let _ = stopped.await;
    }));
    let mut stream = TcpStream::connect(address).await?;
    let body = json!({"title":"Interrupted","includeTasks":true}).to_string();
    let request = format!(
        "POST {source}/copy HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {}\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        owner.token,
        body.len(),
    );
    stream.write_all(request.as_bytes()).await?;
    timeout(Duration::from_secs(10), async {
        while !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT FROM pg_locks WHERE locktype='advisory'
             AND database=(SELECT oid FROM pg_database WHERE datname=current_database())
             AND classid=282 AND objid=1 AND NOT granted)",
        )
        .fetch_one(&mut *blocker)
        .await?
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        Ok::<_, sqlx::Error>(())
    })
    .await??;
    // The trigger has observed the new tasks, but other connections see only the original.
    assert_eq!(owner.get("/api/v1/projects").await.body["total"], 1);
    drop(stream);
    stop.send(()).expect("server still running");
    server.await??;
    blocker.rollback().await?;
    // Drain the dropped transaction before checking for abandoned records or tombstones.
    let mut check = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock($1, hashtext($2::uuid::text))")
        .bind(i32::from_be_bytes(*b"mown"))
        .bind(Uuid::parse_str(crate::sharing::account(&user))?)
        .execute(&mut *check)
        .await?;
    let after: i64 = sqlx::query_scalar("SELECT count(*) FROM records")
        .fetch_one(&mut *check)
        .await?;
    assert_eq!(after, before);
    Ok(())
}
