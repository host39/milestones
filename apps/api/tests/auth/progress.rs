use axum::Router;
use axum::http::StatusCode;
use axum::http::header::{CACHE_CONTROL, ETAG};
use milestones_database::DbPool;
use serde_json::{Value, json};

use crate::encrypted::{line, start};
use crate::resources::{Client, FIRST, failure, sessions};
use crate::tasks::{FOURTH, SECOND, THIRD, create_item, project};
use crate::{data, goals, projects, read, unauthorized};

const WEIGHTED: &str = "/api/v1/projects/{projectId}/weighted-progress";
const LIST: &str = "/api/v1/planning/progress";
const PATHS: [&str; 5] = [
    "/api/v1/goals/{goalId}/project-counts",
    "/api/v1/projects/{projectId}/progress",
    WEIGHTED,
    "/api/v1/projects/{projectId}/progress-history",
    "/api/v1/projects/{projectId}/tasks/{taskId}/progress",
];

fn missing(template: &str) -> String {
    ["{goalId}", "{projectId}", "{taskId}"]
        .into_iter()
        .fold(template.to_owned(), |path, field| {
            path.replace(field, "018d0000-0000-7000-8000-000000000001")
        })
}

pub async fn anonymous(router: &Router, openapi: &Value) {
    let response = &openapi["paths"][WEIGHTED]["get"]["responses"]["200"];
    let reference = response["content"]["application/json"]["schema"]["$ref"]
        .as_str()
        .expect("details reference");
    let schema = openapi
        .pointer(reference.strip_prefix('#').expect("local reference"))
        .expect("details schema");
    assert_eq!(schema["required"], json!(["data"]));
    let choices = schema["properties"]["data"]["oneOf"]
        .as_array()
        .expect("nullable weighted progress");
    assert!(choices.contains(&json!({"type":"null"})));
    assert_eq!(
        openapi["components"]["schemas"]["ProgressDto"]["properties"]["done"]["maximum"],
        9_007_199_254_740_991u64
    );
    for template in PATHS {
        let operation = &openapi["paths"][template]["get"];
        assert_eq!(operation["security"], json!([{"bearerAuth":[]}]));
        assert!(operation["responses"]["404"].is_object());
        let reply = read(router, &missing(template), None).await;
        unauthorized(&reply);
        assert_eq!(reply.headers[CACHE_CONTROL], "private, no-store");
    }
}

async fn metric(client: &Client<'_>, path: &str, expected: Value) {
    let reply = client.get(path).await;
    assert_eq!(reply.status, StatusCode::OK, "{path}");
    assert_eq!(reply.headers[CACHE_CONTROL], "private, no-store");
    assert!(!reply.headers.contains_key(ETAG));
    assert_eq!(reply.body, json!({"data":expected}), "{path}");
}

async fn absent(client: &Client<'_>, path: &str) {
    let reply = client.get(path).await;
    failure(&reply, StatusCode::NOT_FOUND, "ENTITY_NOT_FOUND");
    assert!(reply.body.get("data").is_none());
    assert_eq!(reply.headers[CACHE_CONTROL], "private, no-store");
}

async fn patch(client: &Client<'_>, path: &str, tag: &str, changes: Value) {
    let reply = client.write("PATCH", path, Some(tag), changes).await;
    assert_eq!(reply.status, StatusCode::OK, "{path}: {}", reply.body);
}

fn counts(open: u32, in_progress: u32, completed: u32) -> Value {
    json!({"open":open, "inProgress":in_progress, "completed":completed})
}

fn weighted(done: f64, total: f64, fraction: f64) -> Value {
    json!({"donePoints":done, "totalPoints":total, "fraction":fraction})
}

async fn lifecycle(owner: &Client<'_>, garden: &str, totals: &str) -> String {
    let progress = format!("{garden}/progress");
    let points = format!("{garden}/weighted-progress");
    metric(owner, &progress, json!({"done":0,"total":0})).await;
    metric(owner, &points, Value::Null).await;
    let tasks = format!("{garden}/tasks");
    let (task, _) = create_item(owner, &tasks, FIRST, json!({"title":"Plant","estimate":0})).await;
    metric(owner, &points, Value::Null).await;
    patch(owner, &task, FIRST, json!({"status":"done"})).await;
    metric(owner, totals, counts(0, 0, 1)).await;
    metric(owner, &progress, json!({"done":1,"total":1})).await;

    let before = owner.get(garden).await;
    patch(owner, &task, SECOND, json!({"estimate":1.5})).await;
    metric(owner, &points, weighted(1.5, 1.5, 1.0)).await;
    assert_eq!(owner.get(garden).await.body, before.body);
    patch(owner, &task, THIRD, json!({"status":"todo"})).await;
    metric(owner, totals, counts(0, 1, 0)).await;
    metric(owner, &progress, json!({"done":0,"total":1})).await;
    metric(owner, &points, weighted(0.0, 1.5, 0.0)).await;
    task
}

async fn subtasks(owner: &Client<'_>, garden: &str, task: &str) {
    let progress = format!("{task}/progress");
    metric(owner, &progress, json!({"done":0,"total":0})).await;
    let (step, body) = create_item(
        owner,
        &format!("{task}/subtasks"),
        FOURTH,
        json!({"title":"Dig","estimate":10}),
    )
    .await;
    patch(owner, &step, FIRST, json!({"status":"done"})).await;
    metric(owner, &progress, json!({"done":1,"total":1})).await;
    metric(
        owner,
        &format!("{garden}/progress"),
        json!({"done":0,"total":1}),
    )
    .await;
    metric(
        owner,
        &format!("{garden}/weighted-progress"),
        weighted(0.0, 1.5, 0.0),
    )
    .await;
    absent(
        owner,
        &format!("{garden}/tasks/{}/progress", data(&body, "id")),
    )
    .await;
    let removed = owner
        .write("DELETE", &step, Some(SECOND), Value::Null)
        .await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT);
    metric(owner, &progress, json!({"done":0,"total":0})).await;
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn scopes_live_progress_to_owner_and_parent(pool: DbPool) {
    let (router, user, root) = sessions(pool).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let other = Client {
        router: &router,
        token: data(&root, "token"),
    };
    for template in PATHS {
        absent(&owner, &missing(template)).await;
    }
    let goal = projects::goal(&owner).await;
    let totals = format!("{}/{goal}/project-counts", goals::COLLECTION);
    metric(&owner, &totals, counts(0, 0, 0)).await;
    let garden = projects::create(&owner, &goal).await;
    metric(&owner, &totals, counts(1, 0, 0)).await;
    let archived = projects::create(&owner, &goal).await;
    metric(&owner, &totals, counts(2, 0, 0)).await;
    patch(&owner, &archived, FIRST, json!({"archived":true})).await;
    metric(&owner, &totals, counts(1, 0, 0)).await;
    let task = lifecycle(&owner, &garden, &totals).await;
    subtasks(&owner, &garden, &task).await;
    let (sibling, _) = create_item(
        &owner,
        &format!("{garden}/tasks"),
        FOURTH,
        json!({"title":"Harvest","estimate":0.5}),
    )
    .await;
    patch(&owner, &sibling, FIRST, json!({"status":"done"})).await;
    metric(
        &owner,
        &format!("{garden}/weighted-progress"),
        weighted(0.5, 2.0, 0.25),
    )
    .await;
    metric(
        &owner,
        &format!("{garden}/progress"),
        json!({"done":1,"total":2}),
    )
    .await;
    for path in [
        totals,
        format!("{garden}/progress"),
        format!("{garden}/weighted-progress"),
        format!("{task}/progress"),
    ] {
        absent(&other, &path).await;
    }
    let wrong = project(&owner).await;
    absent(
        &owner,
        &format!("{}/progress", task.replace(&garden, &wrong)),
    )
    .await;
}

async fn progress_page(client: &Client<'_>, query: &str) -> Value {
    let reply = client.get(&format!("{LIST}{query}")).await;
    assert_eq!(reply.status, StatusCode::OK, "{query}");
    assert_eq!(reply.headers[CACHE_CONTROL], "private, no-store");
    reply.body
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn lists_progress_for_active_projects(pool: DbPool) {
    let (router, user, root) = sessions(pool).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let other = Client {
        router: &router,
        token: data(&root, "token"),
    };
    unauthorized(&read(&router, LIST, None).await);
    assert_eq!(
        progress_page(&owner, "").await,
        json!({"items":[],"total":0})
    );

    let garden = project(&owner).await;
    let empty = project(&owner).await;
    let archived = project(&owner).await;
    patch(&owner, &archived, FIRST, json!({"archived":true})).await;
    let tasks = format!("{garden}/tasks");
    let late = json!({"title":"Late","end":"2020-01-01"});
    create_item(&owner, &tasks, FIRST, late.clone()).await;
    let revision = owner.get(&garden).await.headers[ETAG].clone();
    let (finished, _) = create_item(&owner, &tasks, revision.to_str().expect("tag"), late).await;
    patch(&owner, &finished, FIRST, json!({"status":"done"})).await;
    let revision = owner.get(&garden).await.headers[ETAG].clone();
    create_item(
        &owner,
        &tasks,
        revision.to_str().expect("tag"),
        json!({"title":"Later","end":"9000-01-01"}),
    )
    .await;

    let id = |path: &str| path.rsplit('/').next().expect("project ID").to_owned();
    let first = json!({"id":id(&garden),"progress":{"done":1,"total":3},"overdue":1});
    let second = json!({"id":id(&empty),"progress":{"done":0,"total":0},"overdue":0});
    assert_eq!(
        progress_page(&owner, "").await,
        json!({"items":[first,second],"total":2})
    );
    assert_eq!(
        progress_page(&owner, "?limit=1&offset=1").await,
        json!({"items":[second],"total":2})
    );
    assert_eq!(
        progress_page(&other, "").await,
        json!({"items":[],"total":0})
    );
    failure(
        &owner.get(&format!("{LIST}?limit=0")).await,
        StatusCode::BAD_REQUEST,
        "VALIDATION_ERROR",
    );
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn records_the_first_owner_scoped_progress_observation(pool: DbPool) {
    let (router, user, root) = sessions(pool.clone()).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let other = Client {
        router: &router,
        token: data(&root, "token"),
    };
    let wire = line(&router, &user, false);
    let (device, _) = start(&wire, &user).await;
    let project = project(&owner).await;
    let history = format!("{project}/progress-history");
    metric(&owner, &history, json!([])).await;
    absent(&other, &history).await;
    let (task, _) = create_item(
        &owner,
        &format!("{project}/tasks"),
        FIRST,
        json!({"title":"Plant"}),
    )
    .await;
    device.sync().await.expect("latest records");
    device.maintain().await.expect("first observation");
    let first = owner.get(&history).await;
    assert_eq!(first.status, StatusCode::OK);
    let sample = &first.body["data"][0];
    assert!(
        sample["day"]
            .as_str()
            .and_then(|day| day.parse::<jiff::civil::Date>().ok())
            .is_some()
    );
    assert_eq!(sample["progress"], json!({"done":0,"total":1}));
    patch(&owner, &task, FIRST, json!({"status":"done"})).await;
    device.sync().await.expect("latest records");
    device.maintain().await.expect("repeat observation");
    let repeated = owner.get(&history).await;
    assert_eq!(repeated.body["data"][0], *sample);
    absent(&other, &history).await;
}
