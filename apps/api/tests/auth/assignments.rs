use axum::Router;
use axum::body::Body;
use axum::http::StatusCode;
use axum::http::header::{CACHE_CONTROL, ETAG, LOCATION};
use milestones_database::DbPool;
use serde_json::{Value, json};

use crate::labels;
use crate::resources::{Client, FIRST, failure, sessions};
use crate::tasks::{create_item, project};
use crate::{Reply, data, request, send, unauthorized};

const TASK: &str = "/api/v1/projects/{projectId}/tasks/{taskId}";
const ID: &str = "018d0000-0000-7000-8000-000000000001";
const SECOND: &str = "\"2\"";

pub async fn anonymous(router: &Router, openapi: &Value) {
    for suffix in ["", "/subtasks/{subtaskId}"] {
        let list = format!("{TASK}{suffix}/label-assignments");
        let item = format!("{list}/{{assignmentId}}");
        let paths = &openapi["paths"];
        assert!(paths[&item].get("get").is_none());
        assert!(paths[&list]["post"]["responses"]["201"]["headers"]["ETag"].is_object());
        for status in ["400", "404", "412", "428"] {
            assert!(paths[&item]["delete"]["responses"][status].is_object());
        }
        for (method, path) in [("get", &list), ("post", &list), ("delete", &item)] {
            assert_eq!(paths[path][method]["security"], json!([{"bearerAuth":[]}]));
            let url = path
                .split('/')
                .map(|part| if part.starts_with('{') { ID } else { part })
                .collect::<Vec<_>>()
                .join("/");
            let req = request(&method.to_uppercase(), &url)
                .body(Body::empty())
                .expect("request");
            let reply = send(router, req).await;
            unauthorized(&reply);
            assert_eq!(reply.headers[CACHE_CONTROL], "private, no-store");
        }
    }
    let schema = &openapi["components"]["schemas"]["AssignLabelRequest"];
    assert_eq!(schema["additionalProperties"], false);
    assert_eq!(schema["required"], json!(["labelId"]));
}

pub async fn invalid(router: &Router, token: &str) {
    let client = Client { router, token };
    for suffix in [String::new(), format!("/subtasks/{ID}")] {
        let path = format!("/api/v1/projects/{ID}/tasks/{ID}{suffix}/label-assignments");
        for query in ["limit=101", "offset=-1", "owner=other"] {
            failure(
                &client.get(&format!("{path}?{query}")).await,
                StatusCode::BAD_REQUEST,
                "VALIDATION_ERROR",
            );
        }
        for body in [
            json!({}),
            json!([ID]),
            json!({"labelId":"bad"}),
            json!({"labelId":null}),
            json!({"labelId":ID,"owner":ID}),
        ] {
            failure(
                &client.write("POST", &path, None, body).await,
                StatusCode::BAD_REQUEST,
                "VALIDATION_ERROR",
            );
        }
        let large = client
            .write("POST", &path, None, json!({"labelId":"x".repeat(65536)}))
            .await;
        failure(&large, StatusCode::PAYLOAD_TOO_LARGE, "PAYLOAD_TOO_LARGE");
        let item = format!("{path}/{ID}");
        let missing = client.write("DELETE", &item, None, Value::Null).await;
        failure(
            &missing,
            StatusCode::PRECONDITION_REQUIRED,
            "PRECONDITION_REQUIRED",
        );
        for (url, tag) in [(item, "W/\"1\""), (format!("{path}/bad"), FIRST)] {
            failure(
                &client.write("DELETE", &url, Some(tag), Value::Null).await,
                StatusCode::BAD_REQUEST,
                "VALIDATION_ERROR",
            );
        }
    }
}

fn id(path: &str) -> &str {
    path.rsplit('/').next().expect("resource ID")
}

async fn assign(client: &Client<'_>, path: &str, label: &Value) -> Reply {
    client
        .write("POST", path, None, json!({"labelId":label["id"]}))
        .await
}

async fn created(client: &Client<'_>, path: &str, label: &Value) -> Value {
    let mut reply = assign(client, path, label).await;
    assert_eq!(reply.status, StatusCode::CREATED);
    assert_eq!(reply.headers[ETAG], FIRST);
    assert_eq!(reply.headers[CACHE_CONTROL], "private, no-store");
    let link = data(&reply.body, "id");
    assert_eq!(reply.headers[LOCATION], format!("{path}/{link}"));
    let at = data(&reply.body, "createdAt");
    let work = path.strip_suffix("/label-assignments").expect("collection");
    let (task, subtask_id) = match work.split_once("/subtasks/") {
        Some((task, leaf)) => (task, Some(leaf)),
        None => (work, None),
    };
    let (project, task_id) = task.split_once("/tasks/").expect("task path");
    assert_eq!(
        reply.body,
        json!({"data":{
            "id":link,"labelId":label["id"],"projectId":id(project),"taskId":task_id,
            "subtaskId":subtask_id,"revision":"1","createdAt":at,"updatedAt":at
        }})
    );
    reply.body["data"].take()
}

async fn remove(client: &Client<'_>, path: &str, tag: &str) -> Reply {
    client.write("DELETE", path, Some(tag), Value::Null).await
}

fn missing(reply: &Reply) {
    failure(reply, StatusCode::NOT_FOUND, "ENTITY_NOT_FOUND");
}

async fn lifecycle(
    owner: &Client<'_>,
    other: &Client<'_>,
    path: &str,
    sibling: &str,
    wrong: &str,
    shared: &Value,
) -> Value {
    let first = created(owner, path, shared).await;
    failure(
        &assign(owner, path, shared).await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "DUPLICATE_ASSIGNMENT",
    );
    let link = first["id"].as_str().expect("assignment ID");
    let item = format!("{path}/{link}");
    missing(&other.get(path).await);
    missing(&remove(other, &item, FIRST).await);
    missing(&owner.get(wrong).await);
    missing(&assign(owner, wrong, shared).await);
    for collection in [sibling, wrong] {
        missing(&remove(owner, &format!("{collection}/{link}"), FIRST).await);
    }
    failure(
        &remove(owner, &item, SECOND).await,
        StatusCode::PRECONDITION_FAILED,
        "STALE_REVISION",
    );
    assert_eq!(
        owner.get(path).await.body,
        json!({"items":[first],"total":1})
    );
    let deleted = remove(owner, &item, FIRST).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    assert!(deleted.body.is_null());
    assert_eq!(owner.get(path).await.body, json!({"items":[],"total":0}));
    let next = created(owner, path, shared).await;
    assert_ne!(next["id"], first["id"]);
    missing(&remove(owner, &item, FIRST).await);
    next
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn scopes_assignments_and_preserves_independent_revisions(pool: DbPool) {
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
    let (sibling, _) = create_item(&owner, &tasks, SECOND, json!({"title":"Harvest"})).await;
    let children = format!("{task}/subtasks");
    let (leaf, _) = create_item(&owner, &children, FIRST, json!({"title":"Sow"})).await;
    let (peer, _) = create_item(&owner, &children, SECOND, json!({"title":"Water"})).await;
    let shared = labels::create(&owner, None).await;
    let local = labels::create(&owner, Some(id(&garden))).await;
    let outside = labels::create(&owner, Some(id(&second))).await;
    let foreign = labels::create(&other, None).await;
    let parent_links = format!("{task}/label-assignments");
    let leaf_links = format!("{leaf}/label-assignments");
    let parent_link = lifecycle(
        &owner,
        &other,
        &parent_links,
        &format!("{sibling}/label-assignments"),
        &format!("{second}/tasks/{}/label-assignments", id(&task)),
        &shared,
    )
    .await;
    let leaf_link = lifecycle(
        &owner,
        &other,
        &leaf_links,
        &format!("{peer}/label-assignments"),
        &format!("{sibling}/subtasks/{}/label-assignments", id(&leaf)),
        &shared,
    )
    .await;
    for (path, link) in [(&parent_links, &parent_link), (&leaf_links, &leaf_link)] {
        missing(&assign(&owner, path, &foreign).await);
        missing(&assign(&other, path, &foreign).await);
        failure(
            &assign(&owner, path, &outside).await,
            StatusCode::UNPROCESSABLE_ENTITY,
            "LABEL_SCOPE",
        );
        let assigned = created(&owner, path, &local).await;
        let mut items = [link, &assigned];
        items.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
        assert_eq!(
            owner.get(&format!("{path}?limit=1&offset=1")).await.body,
            json!({"items":[items[1]],"total":2})
        );
    }
    let views = owner.get(&format!("{garden}/views")).await;
    let view = views.body["items"][0]["id"].as_str().expect("view ID");
    let filtered = format!("{garden}/views/{view}/tasks?filter=label%3AReview%20no%3Agoal");
    let page = owner.get(&filtered).await;
    assert_eq!(page.body["total"], 1);
    assert_eq!(page.body["items"][0]["id"], id(&task));
    missing(&other.get(&filtered).await);
    let label = labels::label_path(&local);
    assert_eq!(
        remove(&owner, &label, FIRST).await.status,
        StatusCode::NO_CONTENT
    );
    for (path, link) in [(&parent_links, &parent_link), (&leaf_links, &leaf_link)] {
        assert_eq!(
            owner.get(path).await.body,
            json!({"items":[link],"total":1})
        );
    }
    assert_eq!(owner.get(&filtered).await.body["total"], 1);
    assert_eq!(owner.get(&leaf).await.headers[ETAG], FIRST);
    assert_eq!(
        remove(&owner, &task, "\"3\"").await.status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(owner.get(&filtered).await.body["total"], 0);
    for (path, link) in [(&parent_links, &parent_link), (&leaf_links, &leaf_link)] {
        missing(&owner.get(path).await);
        missing(&assign(&owner, path, &shared).await);
        let item = format!("{path}/{}", link["id"].as_str().expect("assignment ID"));
        missing(&remove(&owner, &item, FIRST).await);
    }
}
