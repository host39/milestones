use axum::Router;
use axum::http::StatusCode;
use axum::http::header::{CACHE_CONTROL, ETAG, LOCATION};
use milestones_database::DbPool;
use serde_json::{Value, json};

use crate::backups::preview_after;
use crate::encrypted::{line, start};
use crate::resources::{Client, FIRST, failure, guarded, sessions};
use crate::tasks::{SECOND, THIRD, create_item, project};
use crate::{Reply, data, read, unauthorized};

const COLLECTION: &str = "/api/v1/dependencies";
const WARNINGS: &str = "/api/v1/dependencies/schedule-warnings";
const ITEM: &str = "/api/v1/dependencies/018d0000-0000-7000-8000-000000000001";
const ID: &str = "018d0000-0000-7000-8000-000000000002";

pub async fn anonymous(router: &Router, openapi: &Value) {
    let item = "/api/v1/dependencies/{dependencyId}";
    guarded(router, openapi, COLLECTION, ITEM, item).await;
    unauthorized(&read(router, WARNINGS, None).await);
    unauthorized(
        &read(
            router,
            &format!("/api/v1/projects/{ID}/task-dependencies"),
            None,
        )
        .await,
    );
    let paths = &openapi["paths"];
    assert_eq!(
        paths["/api/v1/projects/{projectId}/task-dependencies"]["get"]["security"],
        json!([{"bearerAuth":[]}])
    );
    assert_eq!(
        paths[WARNINGS]["get"]["security"],
        json!([{"bearerAuth":[]}])
    );

    let headers = &paths[COLLECTION]["post"]["responses"]["201"]["headers"];
    assert!(headers["Location"].is_object() && headers["ETag"].is_object());
    for method in ["patch", "delete"] {
        let route = &paths[item][method];
        assert_eq!(route["parameters"][1]["name"], "If-Match");
        assert_eq!(route["parameters"][1]["required"], true);
        for status in ["400", "404", "412", "428"] {
            assert!(route["responses"][status].is_object());
        }
    }
    let schemas = &openapi["components"]["schemas"];
    let request = &schemas["DependencyRequest"];
    assert_eq!(request["required"], json!(["blocker", "blocked"]));
    assert_eq!(request["additionalProperties"], false);
    let paths = schemas["DependencyPath"]["oneOf"]
        .as_array()
        .expect("paths");
    assert_eq!(paths.len(), 3);
    for (index, variant) in paths.iter().enumerate() {
        let fields = variant["required"].as_array().expect("path fields");
        assert_eq!(fields.len(), index + 2);
        assert_eq!(variant["maxProperties"], fields.len());
        assert!(fields.contains(&json!("kind")));
        for name in ["projectId", "taskId", "subtaskId"].iter().take(index + 1) {
            assert_eq!(variant["properties"][*name]["format"], "uuid");
        }
    }
    assert_eq!(schemas["DependencyEndpoint"]["additionalProperties"], false);
    assert_eq!(
        schemas["DependencyDto"]["properties"]["revision"]["type"],
        "string"
    );
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn project_task_dependencies_are_scoped_and_paged(pool: DbPool) {
    let (router, user, root) = sessions(pool).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let other = Client {
        router: &router,
        token: data(&root, "token"),
    };
    let project_url = project(&owner).await;
    let neighbor = project(&owner).await;
    let foreign = project(&other).await;
    let tasks = format!("{project_url}/tasks");
    let (parent, first) = create_item(&owner, &tasks, FIRST, json!({"title":"First"})).await;
    let (_, second) = create_item(&owner, &tasks, SECOND, json!({"title":"Second"})).await;
    let (_, third) = create_item(&owner, &tasks, THIRD, json!({"title":"Third"})).await;
    let (_, leaf) = create_item(
        &owner,
        &format!("{parent}/subtasks"),
        FIRST,
        json!({"title":"Leaf"}),
    )
    .await;
    let (_, outside) = create_item(
        &owner,
        &format!("{neighbor}/tasks"),
        FIRST,
        json!({"title":"Outside"}),
    )
    .await;
    let task_path = |item: &Value| json!({"kind":"task","projectId":item["data"]["projectId"],"taskId":data(item,"id")});
    let a = task_path(&first);
    let b = task_path(&second);
    let c = task_path(&third);
    let leaf = json!({"kind":"subtask","projectId":a["projectId"],"taskId":a["taskId"],"subtaskId":data(&leaf,"id")});
    let (_, one) = create(&owner, &a, &b).await;
    let (_, two) = create(&owner, &b, &c).await;
    create(&owner, &leaf, &b).await;
    create(&owner, &task_path(&outside), &b).await;

    let url = format!("{project_url}/task-dependencies");
    let mut edges = [one, two];
    edges.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
    let page = owner.get(&format!("{url}?limit=1&offset=1")).await;
    assert_eq!(page.status, StatusCode::OK);
    assert_eq!(page.headers[CACHE_CONTROL], "private, no-store");
    assert_eq!(page.body, json!({"items":[edges[1]],"total":2}));
    assert_eq!(
        owner
            .get(&format!("{neighbor}/task-dependencies"))
            .await
            .body,
        json!({"items":[],"total":0})
    );
    missing(&other.get(&url).await);
    missing(&owner.get(&format!("{foreign}/task-dependencies")).await);
    invalid_request(&owner.get(&format!("{url}?limit=101")).await);

    let revision = owner.get(&project_url).await.headers[ETAG]
        .to_str()
        .unwrap()
        .to_owned();
    let archived = owner
        .write(
            "PATCH",
            &project_url,
            Some(&revision),
            json!({"archived":true}),
        )
        .await;
    assert_eq!(archived.status, StatusCode::OK);
    let page = owner.get(&url).await;
    assert_eq!(page.status, StatusCode::OK);
    assert_eq!(page.body, json!({"items":edges,"total":2}));
}

pub async fn invalid(router: &Router, token: &str) {
    let client = Client { router, token };
    for path in [
        "/api/v1/dependencies/bad",
        "/api/v1/dependencies?limit=101",
        "/api/v1/dependencies?offset=-1",
        "/api/v1/dependencies?owner=other",
    ] {
        invalid_request(&client.get(path).await);
    }
    for method in ["PATCH", "DELETE"] {
        let missing = client.write(method, ITEM, None, json!({})).await;
        failure(
            &missing,
            StatusCode::PRECONDITION_REQUIRED,
            "PRECONDITION_REQUIRED",
        );
        let weak = client.write(method, ITEM, Some("W/\"1\""), json!({})).await;
        invalid_request(&weak);
        assert_eq!(weak.body["field"], "If-Match");
    }
    let project = json!({"kind":"project","projectId":ID});
    let task = json!({"kind":"task","projectId":ID,"taskId":ID});
    for (method, url, tag) in [("POST", COLLECTION, None), ("PATCH", ITEM, Some(FIRST))] {
        for body in [
            json!([project, task]),
            json!({"blocker":["project",ID],"blocked":task}),
            json!({"blocker":project,"blocked":["task",ID,ID]}),
            json!({"blocker":task}),
            json!({"blocked":task}),
            json!({"blocker":project,"blocked":null}),
            json!({"blocker":project,"blocked":task,"ownerId":ID}),
            json!({"blocker":{"kind":"goal","goalId":ID},"blocked":project}),
            json!({"blocker":{"kind":"task","taskId":ID},"blocked":project}),
            json!({"blocker":task,"blocked":{"kind":"project","projectId":ID,"taskId":ID}}),
            json!({"blocker":task,"blocked":{"kind":"subtask","projectId":ID,"subtaskId":ID}}),
        ] {
            invalid_request(&client.write(method, url, tag, body).await);
        }
        let invalid =
            json!({"kind":"subtask","projectId":ID,"taskId":ID,"subtaskId":ID.replace('-', "")});
        let reply = client.write(method, url, tag, edge(&task, &invalid)).await;
        invalid_request(&reply);
        assert_eq!(reply.body["field"], "blocked.subtaskId");
        let large = client
            .write(method, url, tag, json!({"blocker":"x".repeat(65536)}))
            .await;
        failure(&large, StatusCode::PAYLOAD_TOO_LARGE, "PAYLOAD_TOO_LARGE");
    }
}

fn invalid_request(reply: &Reply) {
    failure(reply, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
}

fn missing(reply: &Reply) {
    failure(reply, StatusCode::NOT_FOUND, "ENTITY_NOT_FOUND");
}

fn edge(blocker: &Value, blocked: &Value) -> Value {
    json!({"blocker":blocker, "blocked":blocked})
}

fn project_path(url: &str) -> Value {
    json!({"kind":"project","projectId":url.rsplit('/').next().expect("project ID")})
}

fn identity(path: &Value) -> Value {
    let kind = path["kind"].as_str().expect("kind");
    json!({"kind":kind,"id":path[format!("{kind}Id")]})
}

async fn create(owner: &Client<'_>, blocker: &Value, blocked: &Value) -> (String, Value) {
    let mut reply = owner
        .write("POST", COLLECTION, None, edge(blocker, blocked))
        .await;
    assert_eq!(reply.status, StatusCode::CREATED);
    assert_eq!(reply.headers[ETAG], FIRST);
    assert_eq!(reply.headers[CACHE_CONTROL], "private, no-store");
    let id = data(&reply.body, "id");
    let url = format!("{COLLECTION}/{id}");
    assert_eq!(reply.headers[LOCATION], url);
    let at = data(&reply.body, "createdAt");
    assert_eq!(
        reply.body,
        json!({"data":{
            "id":id,"blocker":identity(blocker),"blocked":identity(blocked),
            "revision":"1","createdAt":at,"updatedAt":at
        }})
    );
    let current = owner.get(&url).await;
    assert_eq!(current.status, StatusCode::OK);
    assert_eq!(current.headers[ETAG], FIRST);
    assert_eq!(current.body, reply.body);
    (url, reply.body["data"].take())
}

async fn remove(client: &Client<'_>, url: &str, tag: &str) -> Reply {
    client.write("DELETE", url, Some(tag), Value::Null).await
}

async fn hidden(client: &Client<'_>, url: &str, replacement: Value) {
    missing(&client.get(url).await);
    missing(&client.write("PATCH", url, Some(FIRST), replacement).await);
    missing(&remove(client, url, FIRST).await);
}

async fn redirect(
    owner: &Client<'_>,
    url: &str,
    first: &Value,
    subtask: &Value,
    task: &Value,
    project: &Value,
) {
    // The graph is subtask -> task -> project.
    for body in [
        edge(task, task),
        edge(task, project),
        edge(project, subtask),
    ] {
        invalid_request(&owner.write("POST", COLLECTION, None, body).await);
    }
    for body in [edge(task, project), edge(project, task)] {
        invalid_request(&owner.write("PATCH", url, Some(FIRST), body).await);
    }
    let same = owner
        .write("PATCH", url, Some(FIRST), edge(subtask, task))
        .await;
    assert_eq!(same.status, StatusCode::OK);
    assert_eq!(same.headers[ETAG], FIRST);
    assert_eq!(same.body["data"], *first);

    // This redirection only becomes legal when the previous edge is excluded.
    let next = owner
        .write("PATCH", url, Some(FIRST), edge(project, subtask))
        .await;
    assert_eq!(next.status, StatusCode::OK);
    assert_eq!(next.headers[ETAG], SECOND);
    assert_eq!(next.body["data"]["id"], first["id"]);
    assert_eq!(next.body["data"]["revision"], "2");
    assert_eq!(next.body["data"]["blocker"], identity(project));
    assert_eq!(next.body["data"]["blocked"], identity(subtask));
    for reply in [
        owner
            .write("PATCH", url, Some(FIRST), edge(project, subtask))
            .await,
        remove(owner, url, FIRST).await,
    ] {
        failure(&reply, StatusCode::PRECONDITION_FAILED, "STALE_REVISION");
    }
    assert_eq!(owner.get(url).await.body, next.body);
    let deleted = remove(owner, url, SECOND).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    assert!(deleted.body.is_null());
    hidden(owner, url, edge(project, subtask)).await;
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn edits_directed_dependencies_within_one_account(pool: DbPool) {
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
    let market = project_path(&project(&owner).await);
    let foreign = project_path(&project(&other).await);
    let another = project_path(&project(&other).await);
    let tasks = format!("{garden}/tasks");
    let (parent, plant) = create_item(&owner, &tasks, FIRST, json!({"title":"Plant"})).await;
    let (_, harvest) = create_item(&owner, &tasks, SECOND, json!({"title":"Harvest"})).await;
    let (_, sow) = create_item(
        &owner,
        &format!("{parent}/subtasks"),
        FIRST,
        json!({"title":"Sow"}),
    )
    .await;
    let project_id = data(&plant, "projectId");
    let task_id = data(&plant, "id");
    let leaf_id = data(&sow, "id");
    let task = json!({"kind":"task","projectId":project_id,"taskId":task_id});
    let subtask =
        json!({"kind":"subtask","projectId":project_id,"taskId":task_id,"subtaskId":leaf_id});
    let (first_url, first) = create(&owner, &subtask, &task).await;
    let (second_url, second) = create(&owner, &task, &market).await;
    hidden(&other, &first_url, edge(&foreign, &another)).await;
    assert_eq!(
        other.get(COLLECTION).await.body,
        json!({"items":[],"total":0})
    );
    for endpoint in [
        foreign,
        json!({"kind":"task","projectId":market["projectId"],"taskId":task_id}),
        json!({"kind":"subtask","projectId":project_id,"taskId":data(&harvest,"id"),"subtaskId":leaf_id}),
    ] {
        missing(
            &owner
                .write("POST", COLLECTION, None, edge(&market, &endpoint))
                .await,
        );
        missing(
            &owner
                .write("PATCH", &first_url, Some(FIRST), edge(&endpoint, &market))
                .await,
        );
    }
    let mut items = [&first, &second];
    items.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
    let page = owner.get(&format!("{COLLECTION}?limit=1&offset=1")).await;
    assert_eq!(page.headers[CACHE_CONTROL], "private, no-store");
    assert_eq!(page.body, json!({"items":[items[1]],"total":2}));
    redirect(&owner, &first_url, &first, &subtask, &task, &market).await;
    assert_eq!(
        owner.get(COLLECTION).await.body,
        json!({"items":[second],"total":1})
    );
    let (device, _) = start(&line(&router, &user, false), &user).await;
    preview_after(&device, "deleting a dependency").await;
    let (replacement, _) = create(&owner, &market, &subtask).await;
    assert_ne!(replacement, first_url);
    assert_eq!(
        remove(&owner, &parent, SECOND).await.status,
        StatusCode::NO_CONTENT
    );
    for url in [&replacement, &second_url] {
        hidden(&owner, url, edge(&market, &project_path(&garden))).await;
    }
    for endpoint in [task, subtask] {
        missing(
            &owner
                .write("POST", COLLECTION, None, edge(&endpoint, &market))
                .await,
        );
    }
    assert_eq!(
        owner.get(COLLECTION).await.body,
        json!({"items":[],"total":0})
    );
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn schedule_warnings_follow_dates_without_revising_the_edge(pool: DbPool) {
    let (router, user, root) = sessions(pool).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let other = Client {
        router: &router,
        token: data(&root, "token"),
    };
    let project = project(&owner).await;
    let (task, created) = create_item(
        &owner,
        &format!("{project}/tasks"),
        FIRST,
        json!({"title":"Dependent","start":"2028-02-29"}),
    )
    .await;
    let blocker = project_path(&project);
    let blocked =
        json!({"kind":"task","projectId":blocker["projectId"],"taskId":data(&created, "id")});
    let (url, dependency) = create(&owner, &blocker, &blocked).await;

    let empty = json!({"items":[], "total":0});
    assert_eq!(owner.get(WARNINGS).await.body, empty);
    let dates = owner
        .write("PATCH", &project, Some(SECOND), json!({"end":"2028-03-01"}))
        .await;
    assert_eq!(dates.status, StatusCode::OK);
    let warnings = owner.get(WARNINGS).await;
    assert_eq!(warnings.status, StatusCode::OK);
    assert_eq!(warnings.headers[CACHE_CONTROL], "private, no-store");
    assert_eq!(
        warnings.body,
        json!({"items":[{
        "dependency":dependency, "blockerFinish":"2028-03-01", "blockedStart":"2028-02-29"
    }], "total":1})
    );
    assert_eq!(other.get(WARNINGS).await.body, empty);

    let task = owner
        .write("PATCH", &task, Some(FIRST), json!({"start":"2028-03-01"}))
        .await;
    assert_eq!(task.status, StatusCode::OK);
    assert_eq!(owner.get(WARNINGS).await.body, empty);
    assert_eq!(owner.get(&url).await.headers[ETAG], FIRST);
}
