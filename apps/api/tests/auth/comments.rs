use axum::http::StatusCode;
use axum::http::header::{CACHE_CONTROL, LOCATION};
use milestones_database::DbPool;
use serde_json::{Value, json};

use crate::projects::COLLECTION;
use crate::resources::{Client, FIRST, failure, sessions};
use crate::sharing::{account, join};
use crate::{data, read, register, unauthorized};

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn task_comments_follow_the_role_in_the_project(pool: DbPool) {
    let (router, user, root) = sessions(pool).await;
    let other = register(&router, "reviewer", None).await;
    let client = |session| Client {
        router: &router,
        token: data(session, "token"),
    };
    let (owner, writer, reader) = (client(&user), client(&root), client(&other));
    let (project_id, project_url, task_id) = task(&owner, "Launch").await;
    let (_, _, unrelated_task) = task(&owner, "Internal").await;
    let comments = format!("{project_url}/tasks/{task_id}/comments");
    let misplaced = format!("/api/v1/projects/{project_id}/tasks/{unrelated_task}/comments");
    let signed_out = read(&router, &comments, None).await;
    unauthorized(&signed_out);
    assert_eq!(signed_out.headers[CACHE_CONTROL], "private, no-store");
    assert_eq!(
        owner.get(&comments).await.body,
        json!({"items":[],"total":0})
    );
    missing(&reader, &comments).await;
    assert_denied_post(&reader, &comments, StatusCode::NOT_FOUND).await;

    let plain = "<script>alert(1)</script>\nHandoff notes.";
    let posted = owner
        .write("POST", &comments, None, json!({"body":plain}))
        .await;
    assert_eq!(posted.status, StatusCode::CREATED);
    assert_eq!(posted.headers[CACHE_CONTROL], "private, no-store");
    assert_eq!(posted.body["data"]["authorId"], account(&user));
    assert_eq!(posted.body["data"]["body"], plain);
    assert_eq!(
        posted.body["data"]["authorName"],
        user["data"]["user"]["displayName"]
    );
    for bad in [
        json!({"body":" \r\n\t "}),
        json!({"body":" \u{feff} "}),
        json!({"body":"wrong\u{7}control"}),
        json!({"body":"x".repeat(2001)}),
        json!({"body":"Impersonation", "authorId":account(&root)}),
    ] {
        assert_eq!(
            owner.write("POST", &comments, None, bad).await.status,
            StatusCode::BAD_REQUEST
        );
    }

    join(&owner, &reader, &project_url, "reviewer", "viewer").await;
    assert_eq!(
        reader.get(&comments).await.body,
        json!({"items":[posted.body["data"]],"total":1})
    );
    assert_denied_post(&reader, &comments, StatusCode::FORBIDDEN).await;
    missing(&reader, &misplaced).await;

    join(&owner, &writer, &project_url, "root", "editor").await;
    assert_denied_post(&writer, &misplaced, StatusCode::NOT_FOUND).await;
    let reply = writer
        .write("POST", &comments, None, json!({"body":"Ready for review."}))
        .await;
    assert_eq!(reply.status, StatusCode::CREATED);
    assert_eq!(reply.body["data"]["authorId"], account(&root));
    let page = reader.get(&format!("{comments}?limit=1")).await;
    assert_eq!(page.body, json!({"items":[reply.body["data"]],"total":2}));

    let original = format!("{comments}/{}", data(&posted.body, "id"));
    let response = format!("{comments}/{}", data(&reply.body, "id"));
    for member in [&reader, &writer] {
        assert_delete(member, &original, StatusCode::FORBIDDEN).await;
    }
    let wrong = format!("{misplaced}/{}", data(&reply.body, "id"));
    assert_delete(&owner, &wrong, StatusCode::NOT_FOUND).await;
    let extra = writer
        .write("POST", &comments, None, json!({"body":"Mistake"}))
        .await;
    let extra = format!("{comments}/{}", data(&extra.body, "id"));
    assert_delete(&writer, &extra, StatusCode::NO_CONTENT).await;
    assert_delete(&writer, &extra, StatusCode::NOT_FOUND).await;

    // The comment stays after its author leaves. Encrypted name lookup requires a current relationship.
    let member = format!("{project_url}/members/{}", account(&root));
    let left = writer.write("DELETE", &member, None, Value::Null).await;
    assert_eq!(left.status, StatusCode::NO_CONTENT);
    missing(&writer, &comments).await;
    assert_denied_post(&writer, &comments, StatusCode::NOT_FOUND).await;
    let mut expected = reply.body["data"].clone();
    if crate::device::is_selected() {
        expected["authorName"] = Value::Null;
    }
    assert_eq!(reader.get(&comments).await.body["items"][0], expected);
    assert_delete(&writer, &response, StatusCode::NOT_FOUND).await;
    assert_delete(&owner, &response, StatusCode::NO_CONTENT).await;
    assert_eq!(
        reader.get(&comments).await.body,
        json!({"items":[posted.body["data"]],"total":1})
    );
}

async fn assert_delete(client: &Client<'_>, path: &str, status: StatusCode) {
    let reply = client.write("DELETE", path, None, Value::Null).await;
    assert_eq!(reply.status, status);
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

async fn assert_denied_post(client: &Client<'_>, path: &str, status: StatusCode) {
    let reply = client
        .write("POST", path, None, json!({"body":"Do not save"}))
        .await;
    assert_eq!(reply.status, status);
}
