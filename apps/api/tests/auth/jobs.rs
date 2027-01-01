use axum::Router;
use axum::http::StatusCode;
use axum::http::header::CACHE_CONTROL;
use milestones_core::domains::jobs::{Job, JobFailure};
use milestones_database::DbPool;
use milestones_database::repositories::PgJobRepository;
use serde_json::{Value, json};

use crate::resources::raw_sessions;
use crate::{data, read, unauthorized};

const PATH: &str = "/api/v1/admin/jobs";

pub async fn anonymous(router: &Router, openapi: &Value) {
    let route = &openapi["paths"][PATH]["get"];
    assert_eq!(route["security"], json!([{"bearerAuth":[]}]));
    assert_eq!(route["operationId"], "listJobs");
    let reply = read(router, PATH, None).await;
    unauthorized(&reply);
    assert_eq!(reply.headers[CACHE_CONTROL], "private, no-store");
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn only_administrators_read_job_status(pool: DbPool) {
    let (router, user, root) = raw_sessions(pool.clone()).await;
    let jobs = PgJobRepository::new(pool);
    jobs.register(Job::PurgeAuth).await.expect("register");
    jobs.claim(Job::PurgeAuth)
        .await
        .expect("claim")
        .expect("due")
        .finish(Err(JobFailure::Timeout))
        .await
        .expect("finish");
    let denied = read(&router, PATH, Some(data(&user, "token"))).await;
    assert_eq!(denied.status, StatusCode::FORBIDDEN);
    let reply = read(&router, PATH, Some(data(&root, "token"))).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.headers[CACHE_CONTROL], "private, no-store");
    assert_eq!(reply.body["total"], 1);
    let row = &reply.body["items"][0];
    assert_eq!(row["name"], "auth.purge");
    assert_eq!(row["cadenceSeconds"], 3600);
    assert_eq!(row["lastError"], "timed_out");
    assert_eq!(row["failures"], 1);
    assert!(row["nextRunAt"].as_str().expect("timestamp").ends_with('Z'));
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_group_is_renewed_after_somebody_left(pool: DbPool) {
    use milestones_api::helpers::jobs::Runner;
    use milestones_database::operations::migrate;
    use rsauth::ports::{RandomTokens, TokenIssuer};
    use tokio::sync::watch;
    use tokio::time::{Duration, sleep, timeout};

    use crate::encrypted::{ask, create, lies::friends, line};
    use crate::mcp::{MCP, call, connection, message, rpc, tokens};
    use crate::resources::Client;
    use crate::{app, register};

    migrate::prepare(&pool, true).await.unwrap();
    let setup = RandomTokens.issue().0;
    let auth = tokens(&pool, setup.expose(), true).await;
    let router = app(pool.clone(), &auth);
    let root = register(&router, "root", Some(setup.expose())).await;
    let user = register(&router, "gardener", None).await;
    let wires = [&user, &root].map(|session| line(&router, session, false));
    let [(owner, _), (member, _)] = friends([&wires[0], &wires[1]], [&user, &root]).await;
    let goal = create(&owner, "/api/v1/goals", json!({"title":"Garden"})).await;
    let members = format!("/api/v1/goals/{goal}/members");
    ask(
        &owner,
        "POST",
        &members,
        "",
        json!({"account":"root","role":"viewer"}),
    )
    .await;
    member.sync().await.expect("invitation");
    ask(
        &member,
        "POST",
        &format!("/api/v1/invitations/{goal}/accept"),
        "",
        Value::Null,
    )
    .await;
    let client = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let (token, _) = connection(&client, "Edit goals", true, false, None).await;
    drop(owner);
    ask(
        &member,
        "DELETE",
        &format!("{members}/{}", member.account()),
        "",
        Value::Null,
    )
    .await;
    drop(member);

    let current = call(&router, &token, "get_goal", json!({"goalId":goal}))
        .await
        .unwrap();
    let edit = json!({"goalId":goal, "revision":current["revision"], "title":"Orchard"});
    let request = message(
        "tools/call",
        json!({"name":"update_goal", "arguments":edit}),
    );
    let refused = rpc(&router, Some(&token), MCP, request, &[]).await;
    assert_eq!(refused.body["error"]["code"], -32000, "{}", refused.body);
    assert!(
        refused.body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Refresh to finish updating access"),
        "{}",
        refused.body
    );

    let jobs = PgJobRepository::new(pool.clone());
    let (stop, shutdown) = watch::channel(false);
    let runner = Runner::start(pool, &auth, None, 90, shutdown);
    timeout(Duration::from_secs(10), async {
        loop {
            if let Some(job) = jobs
                .list()
                .await
                .unwrap()
                .into_iter()
                .find(|job| job.name == "sharing.renew" && job.last_finished_at.is_some())
            {
                assert_eq!(job.cadence_seconds, 60);
                assert_eq!(job.last_error, None);
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("scheduled sharing renewal");
    stop.send_replace(true);
    runner.stop().await;

    let updated = call(&router, &token, "update_goal", edit).await.unwrap();
    assert_eq!(updated["title"], "Orchard");
}
