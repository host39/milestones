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
