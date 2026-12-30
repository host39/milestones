use axum::Router;
use axum::body::Body;
use axum::http::StatusCode;
use axum::http::header::{CACHE_CONTROL, ETAG};
use milestones_database::DbPool;
use serde_json::{Value, json};

use crate::backups::preview_after;
use crate::encrypted::{line, start};
use crate::resources::{Client, FIRST, failure, sessions};
use crate::tasks::{create_item, project};
use crate::{data, request, send, unauthorized};

const TASK: &str = "/api/v1/projects/{projectId}/tasks/{taskId}";
const ID: &str = "018d0000-0000-7000-8000-000000000001";

fn reference(app: &str) -> Value {
    json!({"app":app,"server":"https://peer.example/base","id":" Visit/日?1 "})
}

pub async fn anonymous(router: &Router, openapi: &Value) {
    let schemas = &openapi["components"]["schemas"];
    assert_eq!(schemas["AppLinkDto"]["additionalProperties"], false);
    assert_eq!(
        schemas["AppLinkDto"]["required"],
        json!(["app", "server", "id"])
    );
    assert_eq!(
        schemas["LinkAppDto"]["enum"],
        json!(["taskies", "habits", "milestones"])
    );
    for suffix in ["", "/subtasks/{subtaskId}"] {
        let list = format!("{TASK}{suffix}/links");
        let unlink = format!("{list}/unlink");
        for (method, path) in [("get", &list), ("post", &list), ("post", &unlink)] {
            let op = &openapi["paths"][path][method];
            assert_eq!(op["security"], json!([{"bearerAuth":[]}]));
            let success = if method == "get" { "200" } else { "204" };
            assert!(op["responses"][success]["headers"]["ETag"].is_object());
            if method == "post" {
                for status in ["400", "404", "412", "413", "415", "428"] {
                    assert!(op["responses"][status].is_object());
                }
                assert!(
                    op["parameters"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|p| p["name"] == "If-Match" && p["required"] == true)
                );
                assert_eq!(
                    op["requestBody"]["content"]["application/json"]["schema"]["$ref"],
                    "#/components/schemas/AppLinkDto"
                );
            }
            let url = path
                .replace("{projectId}", ID)
                .replace("{taskId}", ID)
                .replace("{subtaskId}", ID);
            let req = request(&method.to_uppercase(), &url)
                .body(Body::empty())
                .unwrap();
            let reply = send(router, req).await;
            unauthorized(&reply);
            assert_eq!(reply.headers[CACHE_CONTROL], "private, no-store");
        }
    }
}

pub async fn invalid(router: &Router, token: &str) {
    let client = Client { router, token };
    for suffix in [String::new(), format!("/subtasks/{ID}")] {
        let list = format!("/api/v1/projects/{ID}/tasks/{ID}{suffix}/links");
        for path in [&list, &format!("{list}/unlink")] {
            let good = reference("habits");
            let missing = client.write("POST", path, None, good.clone()).await;
            failure(
                &missing,
                StatusCode::PRECONDITION_REQUIRED,
                "PRECONDITION_REQUIRED",
            );
            let weak = client.write("POST", path, Some("W/\"1\""), good).await;
            failure(&weak, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
            for body in [
                json!(["habits", "https://peer.example", "secret"]),
                json!({"app":"habits","server":"https://peer.example","id":"secret","owner":ID}),
                json!({"app":"taskies","server":"https://secret@peer.example","id":ID}),
                json!({"app":"habits","server":"https://peer.example","id":"secret\n"}),
                reference("secret"),
            ] {
                let reply = client.write("POST", path, Some(FIRST), body).await;
                failure(&reply, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
                assert!(!reply.body.to_string().contains("secret"));
            }
            let large = client
                .write("POST", path, Some(FIRST), reference(&"x".repeat(16384)))
                .await;
            failure(&large, StatusCode::PAYLOAD_TOO_LARGE, "PAYLOAD_TOO_LARGE");
        }
    }
}

async fn hidden(client: &Client<'_>, work: &str) {
    let path = format!("{work}/links");
    for reply in [
        client.get(&path).await,
        client
            .write("POST", &path, Some(FIRST), reference("habits"))
            .await,
        client
            .write(
                "POST",
                &format!("{path}/unlink"),
                Some(FIRST),
                reference("habits"),
            )
            .await,
    ] {
        failure(&reply, StatusCode::NOT_FOUND, "ENTITY_NOT_FOUND");
    }
}

async fn edit(client: &Client<'_>, path: &str, app: &str, current: &str, next: &str) {
    let reply = client
        .write("POST", path, Some(current), reference(app))
        .await;
    assert_eq!(reply.status, StatusCode::NO_CONTENT);
    assert_eq!(reply.headers[ETAG], next);
    assert_eq!(reply.headers[CACHE_CONTROL], "private, no-store");
    assert!(reply.body.is_null());
}

async fn lifecycle(client: &Client<'_>, work: &str, initial: i64) {
    let path = format!("{work}/links");
    let unlink = format!("{path}/unlink");
    let tags = [0, 1, 2, 3].map(|offset| format!("\"{}\"", initial + offset));
    let [start, one, two, end] = &tags;
    let empty = client.get(&path).await;
    assert_eq!(empty.headers[ETAG], start.as_str());
    assert_eq!(empty.body, json!({"items":[],"total":0}));
    edit(client, &path, "taskies", start, one).await;
    let duplicate = client
        .write("POST", &path, Some(one), reference("taskies"))
        .await;
    failure(&duplicate, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
    edit(client, &path, "habits", one, two).await;
    let both = client.get(&path).await;
    assert_eq!(both.status, StatusCode::OK);
    assert_eq!(both.headers[ETAG], two.as_str());
    assert_eq!(
        both.body,
        json!({"items":[reference("taskies"),reference("habits")],"total":2})
    );
    edit(client, &unlink, "taskies", two, end).await;
    for url in [&path, &unlink] {
        let stale = client
            .write("POST", url, Some(two), reference("taskies"))
            .await;
        failure(&stale, StatusCode::PRECONDITION_FAILED, "STALE_REVISION");
    }
    edit(client, &unlink, "taskies", end, end).await;
    assert_eq!(client.get(work).await.headers[ETAG], end.as_str());
    assert_eq!(
        client.get(&path).await.body,
        json!({"items":[reference("habits")],"total":1})
    );
    let activity = client.get(&format!("{work}/activity")).await;
    let entries = activity.body["items"].as_array().unwrap();
    assert_eq!(entries.last().unwrap()["changedFields"], json!(["links"]));
    assert!(!activity.body.to_string().contains("peer.example"));
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn scopes_app_links_and_checks_work_revisions(pool: DbPool) {
    let (router, user, root) = sessions(pool).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let other = Client {
        router: &router,
        token: data(&root, "token"),
    };
    let garden = project(&owner).await;
    let second = project(&owner).await;
    let tasks = format!("{garden}/tasks");
    let (task, _) = create_item(&owner, &tasks, FIRST, json!({"title":"Plant"})).await;
    let (sibling, _) = create_item(&owner, &tasks, "\"2\"", json!({"title":"Harvest"})).await;
    let (leaf, _) = create_item(
        &owner,
        &format!("{task}/subtasks"),
        FIRST,
        json!({"title":"Water"}),
    )
    .await;
    lifecycle(&owner, &task, 2).await;
    lifecycle(&owner, &leaf, 1).await;
    let (device, _) = start(&line(&router, &user, false), &user).await;
    let preview = preview_after(&device, "linking and unlinking external work references").await;
    assert_eq!((preview.tasks, preview.subtasks), (2, 1));
    hidden(&other, &task).await;
    hidden(&other, &leaf).await;
    hidden(&owner, &task.replace(&garden, &second)).await;
    hidden(&owner, &leaf.replace(&task, &sibling)).await;
    let deleted = owner
        .write("DELETE", &task, Some("\"5\""), Value::Null)
        .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    hidden(&owner, &task).await;
    hidden(&owner, &leaf).await;
}
