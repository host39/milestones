use axum::http::StatusCode;
use axum::http::header::{CACHE_CONTROL, ETAG, LOCATION};
use axum::{Router, body::Body};
use milestones_client::Engine;
use milestones_database::DbPool;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::backups::preview_after;
use crate::encrypted::{Line, line, start};
use crate::resources::{Client, FIRST, failure, guarded, hidden, sessions};
use crate::sealed::work_tombstone;
use crate::{data, projects, read, request, send, unauthorized};

pub const COLLECTION: &str = "/api/v1/projects/018d0000-0000-7000-8000-000000000001/tasks";
const ITEM: &str = "/api/v1/projects/018d0000-0000-7000-8000-000000000001/tasks/018d0000-0000-7000-8000-000000000002";
const LIST: &str = "/api/v1/projects/{projectId}/tasks";
const TEMPLATE: &str = "/api/v1/projects/{projectId}/tasks/{taskId}";
pub const SECOND: &str = "\"2\"";
pub const THIRD: &str = "\"3\"";
pub const FOURTH: &str = "\"4\"";

pub async fn anonymous(router: &Router, openapi: &Value) {
    for path in [PLANNING, OPEN] {
        let reply = read(router, path, None).await;
        unauthorized(&reply);
        assert!(!reply.headers.contains_key("X-Milestones-Owner"));
        assert_eq!(
            openapi["paths"][path]["get"]["security"],
            json!([{"bearerAuth":[]}])
        );
    }
    unauthorized(&read(router, &format!("{ITEM}/activity"), None).await);
    assert_eq!(
        openapi["paths"][format!("{TEMPLATE}/activity")]["get"]["security"],
        json!([{"bearerAuth":[]}])
    );
    guarded(router, openapi, COLLECTION, ITEM, TEMPLATE).await;
    list_filter(openapi, LIST);
    let req = request("PATCH", COLLECTION)
        .body(Body::empty())
        .expect("request");
    unauthorized(&send(router, req).await);
    assert_eq!(
        openapi["paths"][LIST]["patch"]["security"],
        json!([{"bearerAuth":[]}])
    );
    conditional_writes(openapi, LIST, TEMPLATE, &["projectId", "taskId"]);
    let schemas = &openapi["components"]["schemas"];
    assert_eq!(schemas["CreateTaskRequest"]["required"], json!(["title"]));
    assert_eq!(schemas["PatchTaskRequest"]["minProperties"], 1);
    assert_eq!(schemas["PatchTaskRequest"]["additionalProperties"], false);
    assert_eq!(
        schemas["TaskStatusDto"]["enum"],
        json!(["todo", "inProgress", "done"])
    );
    assert_eq!(
        schemas["PriorityDto"]["enum"],
        json!(["low", "medium", "high", "urgent"])
    );
    let dto = &schemas["TaskDto"];
    assert_eq!(dto["properties"]["revision"]["type"], "string");
    assert_eq!(dto["properties"]["estimate"]["maximum"], 100_000);
    for field in ["parentTaskId", "estimate", "trackedMinutes", "start", "end"] {
        assert!(
            dto["required"]
                .as_array()
                .expect("required")
                .contains(&json!(field))
        );
        assert!(
            dto["properties"][field]["type"]
                .as_array()
                .expect("nullable")
                .contains(&json!("null"))
        );
    }
}

pub fn list_filter(openapi: &Value, path: &str) {
    let params = openapi["paths"][path]["get"]["parameters"]
        .as_array()
        .expect("list parameters");
    for name in ["limit", "offset", "filter"] {
        assert!(params.iter().any(|param| param["name"] == name
            && param["in"] == "query"
            && param["required"] == false));
    }
}

pub fn conditional_writes(openapi: &Value, collection: &str, item: &str, ids: &[&str]) {
    let paths = &openapi["paths"];
    for (template, method) in [(collection, "post"), (item, "patch"), (item, "delete")] {
        let route = &paths[template][method];
        let params = route["parameters"].as_array().expect("parameters");
        let path_ids = if template == collection {
            &ids[..ids.len() - 1]
        } else {
            ids
        };
        assert_eq!(params.len(), path_ids.len() + 1);
        for (param, name) in params.iter().zip(path_ids) {
            assert_eq!(param["name"], *name);
            assert_eq!(param["in"], "path");
        }
        let condition = params.last().expect("If-Match");
        assert_eq!(condition["name"], "If-Match");
        assert_eq!(condition["required"], true);
        for code in ["400", "404", "412", "428"] {
            assert!(route["responses"][code].is_object());
        }
    }
    let headers = &paths[collection]["post"]["responses"]["201"]["headers"];
    assert!(headers["Location"].is_object() && headers["ETag"].is_object());
    assert!(paths[collection]["get"]["responses"]["404"].is_object());
}

pub async fn invalid(router: &Router, token: &str) {
    let client = Client { router, token };
    let id = "018d0000-0000-7000-8000-000000000002";
    let item = json!({"id":id,"revision":"1"});
    for body in [
        json!({"items":[item]}),
        json!({"items":[],"status":"done"}),
        json!({"items":[item,item],"status":"done"}),
        json!({"items":[item],"priority":null}),
        json!({"items":[item],"status":{"done":null}}),
        json!({"items":[item],"status":"done","order":1}),
        json!({"items":[[id,"1"]],"status":"done"}),
        json!({"items":[{"id":id,"revision":"1","ownerId":id}],"status":"done"}),
        json!({"items":[{"id":id,"revision":"01"}],"status":"done"}),
        json!({"items":[{"id":id,"revision":"9223372036854775808"}],"status":"done"}),
        json!({"items":[{"id":id.replace('-',""),"revision":"1"}],"status":"done"}),
        json!({"items":[{"id":"018d0000-0000-4000-8000-000000000002","revision":"1"}],"status":"done"}),
    ] {
        let reply = client.write("PATCH", COLLECTION, None, body).await;
        failure(&reply, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
    }
    for (path, field) in [
        ("/api/v1/projects/invalid/tasks", "projectId"),
        ("/api/v1/projects/invalid/tasks/invalid", "projectId"),
        (
            "/api/v1/projects/018d0000-0000-7000-8000-000000000001/tasks/invalid",
            "taskId",
        ),
    ] {
        let reply = client.get(path).await;
        failure(&reply, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
        assert_eq!(reply.body["field"], field);
    }
    invalid_requests(&client, COLLECTION, ITEM).await;
}

pub async fn invalid_requests(client: &Client<'_>, collection: &str, item: &str) {
    for query in [
        "limit=0",
        "limit=101",
        "offset=-1",
        "ownerId=x",
        "limit=1&limit=2",
    ] {
        let reply = client.get(&format!("{collection}?{query}")).await;
        failure(&reply, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
    }
    for (method, path) in [("POST", collection), ("PATCH", item), ("DELETE", item)] {
        let missing = client.write(method, path, None, json!({})).await;
        failure(
            &missing,
            StatusCode::PRECONDITION_REQUIRED,
            "PRECONDITION_REQUIRED",
        );
        let weak = client.write(method, path, Some("W/\"1\""), json!({})).await;
        failure(&weak, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
    }
    invalid_bodies(client, collection, item).await;
}

async fn invalid_bodies(client: &Client<'_>, collection: &str, item: &str) {
    for (method, path) in [("POST", collection), ("PATCH", item)] {
        for body in [
            json!({}),
            json!(["Plant"]),
            json!({"title":"X","projectId":"other"}),
            json!({"title":"X","ownerId":"other"}),
            json!({"title":"X","revision":"1"}),
            json!({"title":"X","parentTaskId":null}),
            json!({"title":"X","priority":{"high":null}}),
            json!({"title":"X","priority":null}),
            json!({"title":"X","trackedMinutes":-1}),
            json!({"title":"X","order":4294967296u64}),
            json!({"title":"X","estimate":100000.1}),
            json!({"title":"X","start":"2027-02-29"}),
            json!({"title":"X","end":"2028-03-01T00:00:00Z"}),
        ] {
            let reply = client.write(method, path, Some(FIRST), body).await;
            failure(&reply, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
        }
        let large = client
            .write(
                method,
                path,
                Some(FIRST),
                json!({"title":"x".repeat(2 * 1024 * 1024)}),
            )
            .await;
        failure(&large, StatusCode::PAYLOAD_TOO_LARGE, "PAYLOAD_TOO_LARGE");
    }
    for body in [
        json!({"title":" "}),
        json!({"title":"Plant","status":"completed"}),
        json!({"title":"Plant","status":null}),
        json!({"title":"Plant","start":"2028-03-01","end":"2028-02-29"}),
    ] {
        let reply = client.write("POST", collection, Some(FIRST), body).await;
        failure(&reply, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
    }
}

pub async fn project(client: &Client<'_>) -> String {
    let created = client
        .write(
            "POST",
            projects::COLLECTION,
            None,
            json!({"title":"Garden"}),
        )
        .await;
    assert_eq!(created.status, StatusCode::CREATED);
    assert_eq!(created.headers[ETAG], FIRST);
    created.headers[LOCATION]
        .to_str()
        .expect("project path")
        .to_owned()
}

pub async fn unavailable(client: &Client<'_>, collection: &str) {
    for reply in [
        client.get(collection).await,
        client
            .write("POST", collection, Some(FIRST), json!({"title":"Plant"}))
            .await,
    ] {
        failure(&reply, StatusCode::NOT_FOUND, "ENTITY_NOT_FOUND");
    }
}

pub async fn create_item(
    client: &Client<'_>,
    collection: &str,
    tag: &str,
    input: Value,
) -> (String, Value) {
    let created = client.write("POST", collection, Some(tag), input).await;
    assert_eq!(created.status, StatusCode::CREATED);
    assert_eq!(created.headers[ETAG], FIRST);
    assert_eq!(created.headers[CACHE_CONTROL], "private, no-store");
    let path = format!("{collection}/{}", data(&created.body, "id"));
    assert_eq!(created.headers[LOCATION], path);
    let stored = client.get(&path).await;
    assert_eq!(stored.status, StatusCode::OK);
    assert_eq!(stored.headers[ETAG], FIRST);
    assert_eq!(stored.body, created.body);
    (path, created.body)
}

async fn create(client: &Client<'_>, collection: &str, project_id: &str) -> String {
    let (path, body) = create_item(client, collection, FIRST, json!({"title":" Plant "})).await;
    let id = data(&body, "id");
    let at = data(&body, "createdAt");
    assert_eq!(
        body,
        json!({"data":{
            "id":id, "projectId":project_id, "parentTaskId":null,
            "title":"Plant", "description":"", "priority":"medium", "order":0,
            "estimate":null, "trackedMinutes":null, "start":null, "end":null,
            "status":"todo", "assignees":[], "revision":"1", "createdAt":at, "updatedAt":at
        }})
    );
    let stale = client
        .write(
            "POST",
            collection,
            Some(FIRST),
            json!({"title":"Duplicate"}),
        )
        .await;
    failure(&stale, StatusCode::PRECONDITION_FAILED, "STALE_REVISION");
    assert_eq!(
        client.get(collection).await.body,
        json!({"items":[body["data"]],"total":1})
    );
    path
}

async fn plan(client: &Client<'_>, path: &str) {
    let patch = json!({
        "description":"Seeds", "priority":"urgent", "order":u32::MAX,
        "estimate":2.5, "trackedMinutes":u32::MAX, "start":"2028-02-29",
        "end":"2028-03-01", "status":"inProgress"
    });
    let changed = client
        .write("PATCH", path, Some(FIRST), patch.clone())
        .await;
    assert_eq!(changed.status, StatusCode::OK);
    assert_eq!(changed.headers[ETAG], SECOND);
    assert_eq!(changed.body["data"]["revision"], "2");
    for (key, value) in patch.as_object().expect("patch") {
        assert_eq!(changed.body["data"][key], *value);
    }
    let same = client
        .write("PATCH", path, Some(SECOND), json!({"title":" Plant "}))
        .await;
    assert_eq!(same.headers[ETAG], SECOND);
    assert_eq!(same.body, changed.body);
    let invalid = client
        .write(
            "PATCH",
            path,
            Some(SECOND),
            json!({"end":"2028-02-28","status":"done"}),
        )
        .await;
    failure(&invalid, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
    for method in ["PATCH", "DELETE"] {
        let stale = client
            .write(method, path, Some(FIRST), json!({"title":"Plant"}))
            .await;
        failure(&stale, StatusCode::PRECONDITION_FAILED, "STALE_REVISION");
    }
    assert_eq!(client.get(path).await.body, changed.body);
}

async fn completion(
    client: &Client<'_>,
    device: &Engine<Line>,
    project: &str,
    collection: &str,
    path: &str,
) {
    let cleared =
        json!({"start":null,"end":null,"estimate":null,"trackedMinutes":null,"status":"done"});
    let done = client.write("PATCH", path, Some(SECOND), cleared).await;
    assert_eq!(done.headers[ETAG], THIRD);
    for field in ["start", "end", "estimate", "trackedMinutes"] {
        assert_eq!(done.body["data"].get(field), Some(&Value::Null));
    }
    assert_eq!(done.body["data"]["description"], "Seeds");
    assert_eq!(done.body["data"]["priority"], "urgent");
    assert_eq!(done.body["data"]["status"], "done");
    let completed = client.get(project).await;
    assert_eq!(completed.headers[ETAG], THIRD);
    assert_eq!(completed.body["data"]["status"], "completed");
    preview_after(device, "completing a task and clearing its dates").await;
    for filter in ["is:done", "status:done"] {
        let reply = client
            .get(&format!("/api/v1/projects?filter={filter}"))
            .await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_eq!(
            reply.body,
            json!({"items":[completed.body["data"]],"total":1})
        );
    }
    paging(client, collection, path).await;
    let reopened = client.get(project).await;
    assert_eq!(reopened.headers[ETAG], FOURTH);
    assert_eq!(reopened.body["data"]["status"], "inProgress");
    let todo = client
        .write("PATCH", path, Some(THIRD), json!({"status":"todo"}))
        .await;
    assert_eq!(todo.headers[ETAG], FOURTH);
    preview_after(device, "reopening a task").await;
}

async fn paging(client: &Client<'_>, collection: &str, path: &str) {
    let input =
        json!({"title":"Dig","estimate":0,"trackedMinutes":0,"priority":"low","end":"2028-03-01"});
    let first = client.write("POST", collection, Some(THIRD), input).await;
    assert_eq!(first.status, StatusCode::CREATED);
    assert_eq!(first.body["data"]["estimate"], 0.0);
    assert_eq!(first.body["data"]["trackedMinutes"], 0);
    let second = client.get(path).await;
    assert_eq!(second.body["data"]["status"], "done");
    let filtered = client
        .get(&format!(
            "{collection}?filter=is%3Adone%20-priority%3Alow&limit=1"
        ))
        .await;
    assert_eq!(
        filtered.body,
        json!({"items":[second.body["data"]],"total":1})
    );
    let empty = client
        .get(&format!("{collection}?filter=is%3Adone&offset=1"))
        .await;
    assert_eq!(empty.body, json!({"items":[],"total":1}));
    let all = client.get(&format!("{collection}?filter=")).await;
    assert_eq!(all.body, client.get(collection).await.body);
    for (offset, item) in [first.body, second.body].iter().enumerate() {
        let page = client
            .get(&format!("{collection}?limit=1&offset={offset}"))
            .await;
        assert_eq!(page.body, json!({"items":[item["data"]],"total":2}));
    }
    let beyond = client.get(&format!("{collection}?offset=2")).await;
    assert_eq!(beyond.body, json!({"items":[],"total":2}));
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn scopes_tasks_and_updates_project_progress(pool: DbPool) {
    let (router, user, root) = sessions(pool).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let other = Client {
        router: &router,
        token: data(&root, "token"),
    };
    let parent = project(&owner).await;
    let project_id = parent.rsplit('/').next().expect("project ID");
    let collection = format!("{parent}/tasks");
    assert_eq!(
        owner.get(&collection).await.body,
        json!({"items":[],"total":0})
    );
    let path = create(&owner, &collection, project_id).await;
    let (device, _) = start(&line(&router, &user, false), &user).await;
    assert_eq!(preview_after(&device, "creating a task").await.tasks, 1);
    let id = path.rsplit('/').next().expect("task ID");
    unavailable(&other, &collection).await;
    unavailable(&owner, COLLECTION).await;
    hidden(&other, &path).await;
    hidden(&owner, ITEM).await;
    let wrong = project(&owner).await;
    hidden(&owner, &format!("{wrong}/tasks/{id}")).await;
    assert_eq!(owner.get(&format!("{wrong}/tasks")).await.body["total"], 0);
    assert_eq!(owner.get(&parent).await.headers[ETAG], SECOND);
    plan(&owner, &path).await;
    preview_after(&device, "planning a task").await;
    assert_eq!(owner.get(&parent).await.headers[ETAG], SECOND);
    completion(&owner, &device, &parent, &collection, &path).await;
    let deleted = owner
        .write("DELETE", &path, Some(FOURTH), Value::Null)
        .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    assert!(deleted.body.is_null());
    assert_eq!(preview_after(&device, "deleting a task").await.tasks, 1);
    hidden(&owner, &path).await;
    assert_eq!(owner.get(&collection).await.body["total"], 1);
    assert_eq!(owner.get(&parent).await.headers[ETAG], "\"6\"");
    let deleted_at = work_tombstone(&owner, &user, id, 5).await;
    let history = owner.get(&format!("{path}/activity")).await;
    assert_eq!(history.status, StatusCode::OK, "{}", history.body);
    let deletion = history.body["items"]
        .as_array()
        .expect("task history")
        .last()
        .expect("deletion event");
    assert_eq!(deletion["revision"], "5");
    assert_eq!(deletion["action"], "deleted");
    assert_eq!(deletion["actorUserId"], user["data"]["user"]["id"]);
    assert_eq!(deletion["occurredAt"], deleted_at);
    let removed = owner
        .write("DELETE", &parent, Some("\"6\""), Value::Null)
        .await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT);
    assert_eq!(preview_after(&device, "deleting a project").await.tasks, 0);
    unavailable(&owner, &collection).await;
    batch(&owner, &other).await;
    assert_eq!(
        preview_after(&device, "bulk task completion").await.tasks,
        2
    );
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn creates_tasks_in_the_requested_status_in_one_revision(pool: DbPool) {
    let (router, user, root) = sessions(pool).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let other = Client {
        router: &router,
        token: data(&root, "token"),
    };
    let parent = project(&owner).await;
    let collection = format!("{parent}/tasks");
    let denied = other
        .write(
            "POST",
            &collection,
            Some(FIRST),
            json!({"title":"Denied","status":"done"}),
        )
        .await;
    failure(&denied, StatusCode::NOT_FOUND, "ENTITY_NOT_FOUND");
    assert_eq!(owner.get(&collection).await.body["total"], 0);
    let (done_path, done) = create_item(
        &owner,
        &collection,
        FIRST,
        json!({"title":"Already done","status":"done"}),
    )
    .await;
    assert_eq!(done["data"]["status"], "done");
    assert_eq!(done["data"]["revision"], "1");
    let completed = owner.get(&parent).await;
    assert_eq!(completed.headers[ETAG], SECOND);
    assert_eq!(completed.body["data"]["status"], "completed");
    assert_eq!(
        owner
            .get(&format!("{collection}?filter=status:done"))
            .await
            .body,
        json!({"items":[done["data"]],"total":1})
    );
    assert_eq!(
        owner
            .get(&format!("{collection}?filter=status:todo"))
            .await
            .body["total"],
        0
    );

    let progress = json!({"title":"In progress now","status":"inProgress","priority":"high"});
    let stale = owner
        .write("POST", &collection, Some(FIRST), progress.clone())
        .await;
    failure(&stale, StatusCode::PRECONDITION_FAILED, "STALE_REVISION");
    assert_eq!(owner.get(&collection).await.body["total"], 1);
    let (_, second) = create_item(&owner, &collection, SECOND, progress).await;
    assert_eq!(second["data"]["status"], "inProgress");
    assert_eq!(second["data"]["priority"], "high");
    assert_eq!(
        owner.get(&parent).await.body["data"]["status"],
        "inProgress"
    );

    let subtasks = format!("{done_path}/subtasks");
    let rejected = owner
        .write(
            "POST",
            &subtasks,
            Some(FIRST),
            json!({"title":"Subtask","status":"done"}),
        )
        .await;
    failure(&rejected, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
    assert_eq!(owner.get(&subtasks).await.body["total"], 0);
}

async fn batch(owner: &Client<'_>, other: &Client<'_>) {
    let parent = project(owner).await;
    let collection = format!("{parent}/tasks");
    let (first, a) = create_item(owner, &collection, FIRST, json!({"title":"Water"})).await;
    let (_, b) = create_item(owner, &collection, SECOND, json!({"title":"Weed"})).await;
    let patch = json!({"items":[{"id": data(&a,"id"), "revision":"1"},{"id":data(&b,"id"),"revision":"1"}],"status":"done","priority":"urgent"});
    let wrong = format!("{}/tasks", project(owner).await);
    for reply in [
        other.write("PATCH", &collection, None, patch.clone()).await,
        owner.write("PATCH", &wrong, None, patch.clone()).await,
    ] {
        failure(&reply, StatusCode::NOT_FOUND, "ENTITY_NOT_FOUND");
    }
    let reply = owner.write("PATCH", &collection, None, patch.clone()).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.body["total"], 2);
    assert_eq!(reply.body["items"][0]["revision"], "2");
    assert_eq!(reply.body["items"][1]["priority"], "urgent");
    assert_eq!(owner.get(&first).await.headers[ETAG], SECOND);
    assert_eq!(owner.get(&parent).await.headers[ETAG], FOURTH);
    let history = owner
        .get(&format!("{first}/activity?offset=1&limit=1"))
        .await;
    assert_eq!(history.body["total"], 2);
    assert_eq!(
        history.body["items"][0]["changedFields"],
        json!(["status", "priority"])
    );
    for reply in [
        other.get(&format!("{first}/activity")).await,
        owner
            .get(&format!("{wrong}/{}/activity", data(&a, "id")))
            .await,
    ] {
        failure(&reply, StatusCode::NOT_FOUND, "ENTITY_NOT_FOUND");
    }
    let stale = owner.write("PATCH", &collection, None, patch).await;
    failure(&stale, StatusCode::PRECONDITION_FAILED, "STALE_REVISION");
}

const PLANNING: &str = "/api/v1/planning/tasks";
const OPEN: &str = "/api/v1/planning/open-tasks";

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn planning_tasks_are_owner_scoped_and_paginated(pool: DbPool) {
    let (router, user, root) = sessions(pool).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let other = Client {
        router: &router,
        token: data(&root, "token"),
    };
    let first = project(&owner).await;
    let second = project(&owner).await;
    let private = project(&other).await;
    create_item(
        &owner,
        &format!("{first}/tasks"),
        FIRST,
        json!({"title":"Dated", "start":"2028-02-01", "end":"2028-02-03"}),
    )
    .await;
    create_item(
        &owner,
        &format!("{second}/tasks"),
        FIRST,
        json!({"title":"Undated"}),
    )
    .await;
    create_item(
        &other,
        &format!("{private}/tasks"),
        FIRST,
        json!({"title":"Private"}),
    )
    .await;

    let first = project_id(&first);
    let second = project_id(&second);
    let private = project_id(&private);
    let path = format!("{PLANNING}?projectIds={first},{second},{private}");
    let all = owner.get(&path).await;
    assert_eq!(all.status, StatusCode::OK);
    assert_eq!(all.body["total"], 2);
    let items = all.body["items"].as_array().expect("task page");
    assert!(
        items
            .iter()
            .any(|item| item["title"] == "Undated" && item["start"].is_null())
    );
    let page = owner.get(&format!("{path}&limit=1&offset=1")).await;
    assert_eq!(page.status, StatusCode::OK);
    assert_eq!(page.body, json!({"items":[items[1]], "total":2}));
    assert_planning_selectors(&owner, first, private).await;

    let open = owner.get(&format!("{OPEN}?limit=1&offset=1")).await;
    assert_eq!(open.status, StatusCode::OK);
    assert_eq!(open.headers[CACHE_CONTROL], "private, no-store");
    assert_eq!(
        open.headers["X-Milestones-Owner"],
        user["data"]["user"]["id"].as_str().expect("owner")
    );
    assert_eq!(open.body["total"], 2);
    assert_eq!(open.body["items"].as_array().expect("page").len(), 1);
    assert_eq!(open.body["items"][0]["projectId"], second);
    assert_eq!(other.get(OPEN).await.body["total"], 1);
    for invalid in ["limit=101", "offset=-1", &format!("projectIds={first}")] {
        failure(
            &owner.get(&format!("{OPEN}?{invalid}")).await,
            StatusCode::BAD_REQUEST,
            "VALIDATION_ERROR",
        );
    }
}

fn project_id(path: &str) -> &str {
    path.rsplit('/').next().expect("project path")
}

async fn assert_planning_selectors(owner: &Client<'_>, project: &str, private: &str) {
    for path in [
        PLANNING.to_owned(),
        format!("{PLANNING}?projectIds="),
        format!("{PLANNING}?projectIds={project},{project}"),
        format!("{PLANNING}?projectIds=invalid"),
        format!("{PLANNING}?projectIds={project}&limit=0"),
        format!("{PLANNING}?projectIds={project}&offset=-1"),
        format!("{PLANNING}?projectIds={project}&unknown=1"),
    ] {
        failure(
            &owner.get(&path).await,
            StatusCode::BAD_REQUEST,
            "VALIDATION_ERROR",
        );
    }
    let hidden = owner.get(&format!("{PLANNING}?projectIds={private}")).await;
    let missing = owner
        .get(&format!("{PLANNING}?projectIds={}", Uuid::now_v7()))
        .await;
    assert_eq!(hidden.status, StatusCode::OK);
    assert_eq!(hidden.body, json!({"items":[], "total":0}));
    assert_eq!(hidden.body, missing.body);
}
