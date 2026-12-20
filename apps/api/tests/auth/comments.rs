use axum::http::StatusCode;
use axum::http::header::{CACHE_CONTROL, LOCATION};
use milestones_database::DbPool;
use serde_json::{Value, json};

use crate::projects::COLLECTION;
use crate::resources::{Client, FIRST, failure, sessions};
use crate::{data, read, register, unauthorized};

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn task_comments_obey_owned_read_write_and_revoked_project_access(pool: DbPool) {
    let (router, user, root) = sessions(pool).await;
    let other = register(&router, "reviewer", None).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let writer = Client {
        router: &router,
        token: data(&root, "token"),
    };
    let reader = Client {
        router: &router,
        token: data(&other, "token"),
    };
    let owner_id = user["data"]["user"]["id"].as_str().expect("owner ID");
    let writer_id = root["data"]["user"]["id"].as_str().expect("writer ID");
    let reader_id = other["data"]["user"]["id"].as_str().expect("reader ID");
    let (project_id, project_url, task_id) = task(&owner, "Launch").await;
    let (_, _, unrelated_task) = task(&owner, "Internal").await;
    let own = format!("{project_url}/tasks/{task_id}/comments");
    let shared = format!("/api/v1/shared-projects/{project_id}/tasks/{task_id}/comments");
    let misplaced = format!("/api/v1/shared-projects/{project_id}/tasks/{unrelated_task}/comments");
    let reader_grant = format!("{project_url}/readers/{reader_id}");
    let writer_grant = format!("{project_url}/readers/{writer_id}");
    let signed_out = read(&router, &shared, None).await;
    unauthorized(&signed_out);
    assert_eq!(signed_out.headers[CACHE_CONTROL], "private, no-store");
    assert_eq!(owner.get(&own).await.body, json!({"items":[],"total":0}));
    missing(&reader, &shared).await;

    let plain = "<script>alert(1)</script>\nHandoff notes.";
    let posted = owner.write("POST", &own, None, json!({"body":plain})).await;
    assert_eq!(posted.status, StatusCode::CREATED);
    assert_eq!(posted.headers[CACHE_CONTROL], "private, no-store");
    assert_eq!(posted.body["data"]["authorId"], owner_id);
    assert_eq!(posted.body["data"]["body"], plain);
    assert_eq!(
        posted.body["data"]["authorName"],
        user["data"]["user"]["displayName"]
    );
    for bad in [
        json!({"body":" \r\n\t "}),
        json!({"body":"wrong\u{7}control"}),
        json!({"body":"x".repeat(2001)}),
        json!({"body":"Impersonation", "authorId":writer_id}),
    ] {
        assert_eq!(
            owner.write("POST", &own, None, bad).await.status,
            StatusCode::BAD_REQUEST
        );
    }

    assert_eq!(
        owner
            .write("PUT", &reader_grant, None, Value::Null)
            .await
            .status,
        StatusCode::NO_CONTENT
    );
    missing(&reader, &shared).await;
    assert_eq!(
        owner
            .write("PUT", &format!("{reader_grant}/tasks"), None, Value::Null)
            .await
            .status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        reader.get(&shared).await.body,
        json!({"items":[posted.body["data"]],"total":1})
    );
    missing(&reader, &own).await;
    assert_denied_post(&reader, &shared).await;
    missing(&reader, &misplaced).await;

    assert_eq!(
        owner
            .write("PUT", &format!("{writer_grant}/write"), None, Value::Null)
            .await
            .status,
        StatusCode::NO_CONTENT
    );
    missing(&writer, &misplaced).await;
    assert_denied_post(&writer, &misplaced).await;
    assert_denied_post(&writer, &own).await;
    let reply = writer
        .write("POST", &shared, None, json!({"body":"Ready for review."}))
        .await;
    assert_eq!(reply.status, StatusCode::CREATED);
    assert_eq!(reply.body["data"]["authorId"], writer_id);
    let page = reader.get(&format!("{shared}?limit=1")).await;
    assert_eq!(page.status, StatusCode::OK);
    assert_eq!(page.headers[CACHE_CONTROL], "private, no-store");
    assert_eq!(page.body, json!({"items":[reply.body["data"]],"total":2}));
    assert_eq!(
        reader.get(&format!("{shared}?limit=1&offset=1")).await.body,
        json!({"items":[posted.body["data"]],"total":2})
    );

    assert_eq!(
        owner
            .write("DELETE", &writer_grant, None, Value::Null)
            .await
            .status,
        StatusCode::NO_CONTENT
    );
    missing(&writer, &shared).await;
    assert_denied_post(&writer, &shared).await;
    assert_eq!(
        reader.get(&shared).await.body["items"][0]["authorId"],
        writer_id
    );
    assert_eq!(
        owner
            .write("DELETE", &reader_grant, None, Value::Null)
            .await
            .status,
        StatusCode::NO_CONTENT
    );
    missing(&reader, &shared).await;
    assert_eq!(owner.get(&own).await.body["total"], 2);
}

pub(crate) async fn task(owner: &Client<'_>, title: &str) -> (String, String, String) {
    let project = owner
        .write("POST", COLLECTION, None, json!({"title":title}))
        .await;
    assert_eq!(project.status, StatusCode::CREATED);
    let project_url = project.headers[LOCATION].to_str().expect("project URL");
    let task = owner
        .write(
            "POST",
            &format!("{project_url}/tasks"),
            Some(FIRST),
            json!({"title":"Handoff"}),
        )
        .await;
    assert_eq!(task.status, StatusCode::CREATED);
    (
        data(&project.body, "id").to_owned(),
        project_url.to_owned(),
        data(&task.body, "id").to_owned(),
    )
}

async fn missing(client: &Client<'_>, path: &str) {
    failure(
        &client.get(path).await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
}

async fn assert_denied_post(client: &Client<'_>, path: &str) {
    failure(
        &client
            .write("POST", path, None, json!({"body":"Do not save"}))
            .await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
}
