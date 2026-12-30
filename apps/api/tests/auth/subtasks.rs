use axum::Router;
use axum::http::StatusCode;
use axum::http::header::ETAG;
use milestones_client::Engine;
use milestones_database::DbPool;
use serde_json::{Value, json};

use crate::backups::preview_after;
use crate::encrypted::{Line, line, start};
use crate::resources::{Client, FIRST, failure, guarded, hidden, sessions};
use crate::tasks::{
    FOURTH, SECOND, THIRD, conditional_writes, create_item, invalid_requests, project, unavailable,
};
use crate::{data, read, unauthorized};

pub const COLLECTION: &str = "/api/v1/projects/018d0000-0000-7000-8000-000000000001/tasks/018d0000-0000-7000-8000-000000000002/subtasks";
const ITEM: &str = "/api/v1/projects/018d0000-0000-7000-8000-000000000001/tasks/018d0000-0000-7000-8000-000000000002/subtasks/018d0000-0000-7000-8000-000000000003";
const LIST: &str = "/api/v1/projects/{projectId}/tasks/{taskId}/subtasks";
const TEMPLATE: &str = "/api/v1/projects/{projectId}/tasks/{taskId}/subtasks/{subtaskId}";

pub async fn anonymous(router: &Router, openapi: &Value) {
    unauthorized(
        &read(
            router,
            "/api/v1/tasks/018d0000-0000-7000-8000-000000000003",
            None,
        )
        .await,
    );
    unauthorized(&read(router, &format!("{ITEM}/activity"), None).await);
    assert_eq!(
        openapi["paths"][format!("{TEMPLATE}/activity")]["get"]["security"],
        json!([{"bearerAuth":[]}])
    );
    guarded(router, openapi, COLLECTION, ITEM, TEMPLATE).await;
    crate::tasks::list_filter(openapi, LIST);
    conditional_writes(
        openapi,
        LIST,
        TEMPLATE,
        &["projectId", "taskId", "subtaskId"],
    );
}

pub async fn invalid(router: &Router, token: &str) {
    let client = Client { router, token };
    for (suffix, field) in [
        ("invalid/tasks/invalid/subtasks/invalid", "projectId"),
        (
            "018d0000-0000-7000-8000-000000000001/tasks/invalid/subtasks/invalid",
            "taskId",
        ),
        (
            "018d0000-0000-7000-8000-000000000001/tasks/018d0000-0000-7000-8000-000000000002/subtasks/invalid",
            "subtaskId",
        ),
    ] {
        let reply = client.get(&format!("/api/v1/projects/{suffix}")).await;
        failure(&reply, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
        assert_eq!(reply.body["field"], field);
    }
    let parent = project(&client).await;
    let tasks = format!("{parent}/tasks");
    let (task, _) = create_item(&client, &tasks, FIRST, json!({"title":"Plant"})).await;
    let collection = format!("{task}/subtasks");
    let (item, _) = create_item(&client, &collection, FIRST, json!({"title":"Water"})).await;
    invalid_requests(&client, &collection, &item).await;
    let deeper = format!("{item}/subtasks");
    for reply in [
        client.get(&deeper).await,
        client
            .write("POST", &deeper, Some(FIRST), json!({"title":"Leaf"}))
            .await,
    ] {
        failure(&reply, StatusCode::NOT_FOUND, "NOT_FOUND");
    }
}

fn id(path: &str) -> &str {
    path.rsplit('/').next().expect("resource ID")
}

async fn scope(owner: &Client<'_>, other: &Client<'_>, task: &str, sibling: &str, leaf: &str) {
    for path in [task, leaf] {
        let permalink = format!("/api/v1/tasks/{}", id(path));
        let scoped = owner.get(path).await;
        let looked_up = owner.get(&permalink).await;
        assert_eq!(looked_up.status, StatusCode::OK);
        assert_eq!(looked_up.body, scoped.body);
        assert_eq!(looked_up.headers[ETAG], scoped.headers[ETAG]);
        failure(
            &other.get(&permalink).await,
            StatusCode::NOT_FOUND,
            "ENTITY_NOT_FOUND",
        );
        failure(
            &owner
                .write("DELETE", &permalink, Some(FIRST), Value::Null)
                .await,
            StatusCode::METHOD_NOT_ALLOWED,
            "METHOD_NOT_ALLOWED",
        );
    }
    unavailable(other, &format!("{task}/subtasks")).await;
    hidden(other, leaf).await;
    for reply in [
        other.get(&format!("{leaf}/activity")).await,
        owner
            .get(&format!("{sibling}/subtasks/{}/activity", id(leaf)))
            .await,
    ] {
        failure(&reply, StatusCode::NOT_FOUND, "ENTITY_NOT_FOUND");
    }
    let empty = format!("{sibling}/subtasks");
    assert_eq!(owner.get(&empty).await.body, json!({"items":[],"total":0}));
    hidden(owner, &format!("{empty}/{}", id(leaf))).await;

    let wrong = project(owner).await;
    let misplaced = format!("{wrong}/tasks/{}/subtasks", id(task));
    unavailable(owner, &misplaced).await;
    hidden(owner, &format!("{misplaced}/{}", id(leaf))).await;

    let tasks = task.rsplit_once('/').expect("task path").0;
    hidden(owner, &format!("{tasks}/{}", id(leaf))).await;
    unavailable(owner, &format!("{tasks}/{}/subtasks", id(leaf))).await;
}

async fn parent(client: &Client<'_>, task: &str, tag: &str) {
    let current = client.get(task).await;
    assert_eq!(current.headers[ETAG], tag);
    assert_eq!(current.body["data"]["status"], "todo");
}

async fn phases(client: &Client<'_>, task: &str, leaf: &str) {
    let stale = client
        .write(
            "POST",
            &format!("{task}/subtasks"),
            Some(FIRST),
            json!({"title":"Late"}),
        )
        .await;
    failure(&stale, StatusCode::PRECONDITION_FAILED, "STALE_REVISION");
    let start = client
        .write(
            "PATCH",
            leaf,
            Some(FIRST),
            json!({"status":"inProgress","estimate":null}),
        )
        .await;
    assert_eq!(start.status, StatusCode::OK);
    assert_eq!(start.headers[ETAG], SECOND);
    assert_eq!(start.body["data"]["status"], "inProgress");
    assert_eq!(start.body["data"].get("estimate"), Some(&Value::Null));
    parent(client, task, SECOND).await;
    for method in ["PATCH", "DELETE"] {
        let stale = client
            .write(method, leaf, Some(FIRST), json!({"status":"done"}))
            .await;
        failure(&stale, StatusCode::PRECONDITION_FAILED, "STALE_REVISION");
    }
    let done = client
        .write("PATCH", leaf, Some(SECOND), json!({"status":"done"}))
        .await;
    assert_eq!(done.headers[ETAG], THIRD);
    assert_eq!(done.body["data"]["status"], "done");
    parent(client, task, THIRD).await;
    let reopen = client
        .write("PATCH", leaf, Some(THIRD), json!({"status":"todo"}))
        .await;
    assert_eq!(reopen.headers[ETAG], FOURTH);
    assert_eq!(reopen.body["data"]["status"], "todo");
    parent(client, task, FOURTH).await;
}

async fn remove(client: &Client<'_>, path: &str, tag: &str) {
    let deleted = client.write("DELETE", path, Some(tag), Value::Null).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    assert!(deleted.body.is_null());
    hidden(client, path).await;
}

async fn backup_work_counts(device: &Engine<Line>, mutation: &str, expected: (u32, u32, u32)) {
    let preview = preview_after(device, mutation).await;
    assert_eq!(
        (preview.projects, preview.tasks, preview.subtasks),
        expected
    );
}

async fn lifecycle(
    client: &Client<'_>,
    device: &Engine<Line>,
    project: &str,
    task: &str,
    sibling: &str,
    leaf: &str,
) {
    let archive = client
        .write("PATCH", project, Some(THIRD), json!({"archived":true}))
        .await;
    assert_eq!(archive.headers[ETAG], FOURTH);
    assert_eq!(archive.body["data"]["archived"], true);
    let permalink = format!("/api/v1/tasks/{}", id(leaf));
    assert_eq!(client.get(&permalink).await.status, StatusCode::OK);
    let collection = format!("{task}/subtasks");
    let (earlier, _) =
        create_item(client, &collection, FOURTH, json!({"title":"Prepare soil"})).await;
    verify_subtask_pages(client, &collection, [earlier.as_str(), leaf]).await;
    remove(client, leaf, FOURTH).await;
    failure(
        &client.get(&permalink).await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    parent(client, task, "\"6\"").await;
    assert_eq!(client.get(&collection).await.body["total"], 1);
    assert_eq!(client.get(project).await.body, archive.body);
    backup_work_counts(
        device,
        "archiving a project and deleting one subtask",
        (2, 2, 1),
    )
    .await;
    remove(client, task, "\"6\"").await;
    unavailable(client, &collection).await;
    hidden(client, &earlier).await;

    let remaining = format!("{sibling}/subtasks");
    let (child, _) = create_item(client, &remaining, FIRST, json!({"title":"Water"})).await;
    remove(client, project, "\"5\"").await;
    unavailable(client, &remaining).await;
    hidden(client, &child).await;
    backup_work_counts(device, "deleting a project with nested work", (1, 0, 0)).await;
    verify_deleted_activity(
        client,
        &[
            (leaf, 5),
            (earlier.as_str(), 2),
            (child.as_str(), 2),
            (task, 7),
            (sibling, 3),
        ],
    )
    .await;
}

async fn verify_subtask_pages(client: &Client<'_>, collection: &str, paths: [&str; 2]) {
    for (offset, path) in paths.into_iter().enumerate() {
        let page = client
            .get(&format!("{collection}?limit=1&offset={offset}"))
            .await;
        assert_eq!(page.body["total"], 2);
        assert_eq!(page.body["items"].as_array().expect("page").len(), 1);
        assert_eq!(page.body["items"][0]["id"], id(path));
    }
}

async fn verify_deleted_activity(client: &Client<'_>, subjects: &[(&str, u64)]) {
    for &(path, total) in subjects {
        let reply = client.get(&format!("{path}/activity")).await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_eq!(reply.body["total"], total);
        let entries = reply.body["items"].as_array().expect("activity");
        assert_eq!(entries[0]["action"], "created");
        assert_eq!(entries.last().expect("deletion")["action"], "deleted");
    }
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn scopes_subtasks_and_advances_only_the_immediate_parent(pool: DbPool) {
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
    let tasks = format!("{garden}/tasks");
    let (task, _) = create_item(&owner, &tasks, FIRST, json!({"title":"Plant"})).await;
    let (sibling, _) = create_item(&owner, &tasks, SECOND, json!({"title":"Harvest"})).await;
    let before = owner.get(&garden).await;
    let collection = format!("{task}/subtasks");
    let input = json!({
        "title":"Sow", "priority":"high", "order":5, "estimate":0.5,
        "start":"2028-02-29", "end":"2028-03-01"
    });
    let (leaf, current) = create_item(&owner, &collection, FIRST, input.clone()).await;
    let query = "filter=priority%3Ahigh%20due%3A%3C%3D2028-03-01";
    let filtered = format!("{collection}?{query}");
    assert_eq!(
        owner.get(&filtered).await.body,
        json!({"items":[current["data"]],"total":1})
    );
    assert_eq!(
        owner.get(&format!("{sibling}/subtasks?{query}")).await.body,
        json!({"items":[],"total":0})
    );
    assert_eq!(
        owner
            .get(&format!("{collection}?filter=is%3Adone"))
            .await
            .body,
        json!({"items":[],"total":0})
    );
    failure(
        &other.get(&filtered).await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    assert_eq!(current["data"]["projectId"], id(&garden));
    assert_eq!(current["data"]["parentTaskId"], id(&task));
    assert_eq!(current["data"]["status"], "todo");
    for (key, value) in input.as_object().expect("planning fields") {
        assert_eq!(current["data"][key], *value);
    }
    parent(&owner, &task, SECOND).await;
    scope(&owner, &other, &task, &sibling, &leaf).await;
    phases(&owner, &task, &leaf).await;
    let page = owner
        .get(&format!("{leaf}/activity?limit=1&offset=1"))
        .await;
    let entry = &page.body["items"][0];
    assert_eq!(entry["actorUserId"], user["data"]["user"]["id"]);
    assert_eq!(entry["changedFields"], json!(["status", "estimate"]));
    assert_eq!(entry["revision"], "2");
    parent(&owner, &sibling, FIRST).await;
    assert_eq!(owner.get(&garden).await.body, before.body);
    let (device, _) = start(&line(&router, &user, false), &user).await;
    lifecycle(&owner, &device, &garden, &task, &sibling, &leaf).await;
}
