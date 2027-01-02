use axum::Router;
use axum::http::StatusCode;
use axum::http::header::CACHE_CONTROL;
use milestones_database::DbPool;
use serde_json::{Value, json};

use crate::resources::{Client, FIRST, failure, sessions};
use crate::tasks::SECOND;
use crate::{data, read, unauthorized};

const PATH: &str = "/api/v1/changes";

pub async fn anonymous(router: &Router, openapi: &Value) {
    let route = &openapi["paths"][PATH]["get"];
    assert_eq!(route["security"], json!([{"bearerAuth":[]}]));
    assert_eq!(route["operationId"], "getChanges");
    let dto = &openapi["components"]["schemas"]["ChangesDto"];
    assert_eq!(dto["required"], json!(["cursor"]));
    assert_eq!(dto["properties"]["cursor"]["type"], "string");
    assert_eq!(dto["additionalProperties"], false);
    let reply = read(router, PATH, None).await;
    unauthorized(&reply);
    assert_eq!(reply.headers[CACHE_CONTROL], "private, no-store");
}

pub async fn cursor(client: &Client<'_>) -> String {
    let reply = client.get(PATH).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.headers[CACHE_CONTROL], "private, no-store");
    let cursor = data(&reply.body, "cursor");
    assert_eq!(reply.body, json!({"data":{"cursor":cursor}}));
    cursor.to_owned()
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn changes_only_expose_the_callers_committed_edits(pool: DbPool) {
    let (router, user, root) = sessions(pool).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let other = Client {
        router: &router,
        token: data(&root, "token"),
    };
    assert_eq!(cursor(&owner).await, "0");
    let created = owner
        .write("POST", "/api/v1/goals", None, json!({"title":"Garden"}))
        .await;
    assert_eq!(created.status, StatusCode::CREATED);
    let path = format!("/api/v1/goals/{}", data(&created.body, "id"));
    assert_eq!(cursor(&owner).await, "1");
    let edit = json!({"title":"Planting"});
    for condition in [FIRST, SECOND] {
        let reply = owner
            .write("PATCH", &path, Some(condition), edit.clone())
            .await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_eq!(cursor(&owner).await, "2");
    }
    let stale = owner.write("DELETE", &path, Some(FIRST), Value::Null).await;
    failure(&stale, StatusCode::PRECONDITION_FAILED, "STALE_REVISION");
    assert_eq!(cursor(&owner).await, "2");
    let retired = owner
        .write("DELETE", &path, Some(SECOND), Value::Null)
        .await;
    assert_eq!(retired.status, StatusCode::NO_CONTENT);
    // The device commits the goal tombstone, then closes the now-empty goal space.
    assert_eq!(cursor(&owner).await, "4");
    assert_eq!(cursor(&other).await, "0");
    let scoped = other.get("/api/v1/changes?ownerId=other").await;
    failure(&scoped, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
}
