//! A blocked read gives the same deterministic pressure on the pool on fast and slow hosts.

use std::time::Duration;

use axum::http::StatusCode;
use milestones_api::helpers::serve::{Limits, serve};
use milestones_core::BoxError;
use milestones_database::DbPool;
use serde_json::json;
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::time::{sleep, timeout};
use uuid::Uuid;

use crate::data;
use crate::resources::{Client, FIRST, sessions};
use crate::tasks::project;

async fn fixture(pool: &DbPool, owner: &Client<'_>) -> Result<String, BoxError> {
    let path = project(owner).await;
    let field = owner
        .write(
            "POST",
            &format!("{path}/fields"),
            Some(FIRST),
            json!({"title":"Cycle","type":"iteration"}),
        )
        .await;
    assert_eq!(field.status, StatusCode::CREATED);
    let id = Uuid::parse_str(data(&field.body, "id"))?;
    sqlx::query(
        "INSERT INTO project_field_iterations
         (owner_id, project_id, field_id, id, ordinal, duration_days, first_date, last_date, previous_end)
         SELECT f.owner_id, f.project_id, f.id, uuidv7(), n, 1, current_date+n, current_date+n,
           CASE WHEN n > 1 THEN current_date+n-1 END
         FROM project_fields f CROSS JOIN generate_series(1,1000) n WHERE f.id=$1",
    ).bind(id).execute(pool).await?;
    sqlx::query(
        "WITH headers AS (
            INSERT INTO records (owner_id, id, kind, created_at, updated_at)
            SELECT f.owner_id, uuidv7(), 'task', 1, 1 FROM project_fields f
            CROSS JOIN generate_series(1,1000) WHERE f.id=$1 RETURNING owner_id, id
        ), tasks AS (
            INSERT INTO work_items (owner_id, project_id, id, kind, title, title_key)
            SELECT h.owner_id, f.project_id, h.id, 'task', 'Plant', 'plant'
            FROM headers h JOIN project_fields f ON f.owner_id=h.owner_id AND f.id=$1
            RETURNING id, owner_id, project_id
        )
        INSERT INTO task_field_values (owner_id, project_id, task_id, field_id, iteration_id, field_type)
        SELECT t.owner_id, t.project_id, t.id, $1, i.id, 'iteration'
        FROM tasks t JOIN project_field_iterations i ON i.field_id=$1 AND i.ordinal=1",
    ).bind(id).execute(pool).await?;
    let mut filter = "-iteration:@next,@next".to_owned();
    for index in 0..31 {
        filter.push_str(&format!(" -label:{index:02}{}", "x".repeat(55)));
    }
    filter.push_str(&"x".repeat(2048 - filter.len()));
    Ok(format!(
        "{path}/tasks?filter={}",
        filter.replace(' ', "%20")
    ))
}

async fn waiting(pool: &DbPool) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT count(*) FROM pg_stat_activity WHERE datname=current_database()
         AND application_name LIKE 'milestones-read-%' AND state='active' AND wait_event_type='Lock'",
    ).fetch_one(pool).await
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn eight_long_filters_leave_room_and_disconnect_cancels_their_queries(
    pool: DbPool,
) -> Result<(), BoxError> {
    let (router, user, admin) = sessions(pool.clone()).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let other = Client {
        router: &router,
        token: data(&admin, "token"),
    };
    let path = fixture(&pool, &owner).await?;
    let page = owner.get(&path).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert_eq!(page.body["total"], 0);

    let mut blocker = pool.begin().await?;
    sqlx::query("LOCK TABLE work_items IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *blocker)
        .await?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let (stop, stopped) = oneshot::channel();
    let server = tokio::spawn(serve(listener, router.clone(), Limits::default(), async {
        let _ = stopped.await;
    }));
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {}\r\n\r\n",
        owner.token
    );
    let mut clients = Vec::new();
    for _ in 0..8 {
        let mut stream = TcpStream::connect(address).await?;
        stream.write_all(request.as_bytes()).await?;
        clients.push(stream);
    }
    timeout(Duration::from_secs(5), async {
        while waiting(&pool).await? == 0 {
            sleep(Duration::from_millis(10)).await;
        }
        Ok::<_, sqlx::Error>(())
    })
    .await??;
    let reply = timeout(Duration::from_secs(2), other.get("/api/v1/goals")).await?;
    assert_eq!(reply.status, StatusCode::OK);
    assert!((1..=3).contains(&waiting(&pool).await?));
    drop(clients);
    // Keep the table locked while the endpoint loses its sockets. A leaked query
    // would remain blocked until the server-side timeout.
    timeout(Duration::from_secs(2), async {
        while waiting(&pool).await? != 0 {
            sleep(Duration::from_millis(10)).await;
        }
        Ok::<_, sqlx::Error>(())
    })
    .await??;
    blocker.rollback().await?;
    stop.send(()).expect("server still running");
    server.await??;
    Ok(())
}
