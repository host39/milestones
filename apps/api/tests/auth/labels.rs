use axum::Router;
use axum::http::StatusCode;
use axum::http::header::{CACHE_CONTROL, ETAG, LOCATION};
use milestones_database::DbPool;
use serde_json::{Value, json};

use crate::backups::preview_after;
use crate::encrypted::{line, start};
use crate::resources::{Client, FIRST, failure, guarded, hidden, sessions};
use crate::tasks::project;
use crate::{data, read, unauthorized};

pub const COLLECTION: &str = "/api/v1/labels";
const ITEM: &str = "/api/v1/labels/018d0000-0000-7000-8000-000000000001";
const AVAILABLE: &str = "/api/v1/projects/018d0000-0000-7000-8000-000000000001/available-labels";
const SECOND: &str = "\"2\"";

pub async fn anonymous(router: &Router, openapi: &Value) {
    let item = "/api/v1/labels/{labelId}";
    guarded(router, openapi, COLLECTION, ITEM, item).await;
    let reply = read(router, AVAILABLE, None).await;
    unauthorized(&reply);
    assert_eq!(reply.headers[CACHE_CONTROL], "private, no-store");
    let paths = &openapi["paths"];
    assert_eq!(
        paths["/api/v1/projects/{projectId}/available-labels"]["get"]["security"],
        json!([{"bearerAuth":[]}])
    );
    assert_eq!(
        paths[COLLECTION]["get"]["parameters"][2]["name"],
        "projectId"
    );
    for method in ["patch", "delete"] {
        let route = &paths[item][method];
        assert_eq!(route["parameters"][1]["name"], "If-Match");
        for status in ["400", "404", "412", "428"] {
            assert!(route["responses"][status].is_object());
        }
    }
    let schemas = &openapi["components"]["schemas"];
    assert_eq!(
        schemas["CreateLabelRequest"]["required"],
        json!(["name", "color"])
    );
    let patch = &schemas["PatchLabelRequest"];
    assert_eq!(patch["additionalProperties"], false);
    assert_eq!(patch["minProperties"], 1);
    assert!(patch["properties"].get("projectId").is_none());
    for schema in ["CreateLabelRequest", "PatchLabelRequest", "LabelDto"] {
        let color = &schemas[schema]["properties"]["color"];
        assert_eq!(color["type"], "array");
        assert_eq!(color["minItems"], 3);
        assert_eq!(color["maxItems"], 3);
        assert_eq!(color["items"]["minimum"], 0);
        assert_eq!(color["items"]["maximum"], 255);
    }
}

pub async fn invalid(router: &Router, token: &str) {
    let client = Client { router, token };
    for path in [
        "/api/v1/labels?limit=0",
        "/api/v1/labels?projectId=bad",
        "/api/v1/labels?owner=other",
        "/api/v1/labels/invalid",
        "/api/v1/projects/invalid/available-labels",
        &format!("{AVAILABLE}?offset=-1"),
    ] {
        failure(
            &client.get(path).await,
            StatusCode::BAD_REQUEST,
            "VALIDATION_ERROR",
        );
    }
    for method in ["PATCH", "DELETE"] {
        let missing = client.write(method, ITEM, None, json!({})).await;
        failure(
            &missing,
            StatusCode::PRECONDITION_REQUIRED,
            "PRECONDITION_REQUIRED",
        );
        let weak = client.write(method, ITEM, Some("W/\"1\""), json!({})).await;
        failure(&weak, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
    }
    for body in [
        json!({}),
        json!({"name":null}),
        json!({"color":null}),
        json!({"description":null}),
        json!({"projectId":null}),
        json!({"owner":"other"}),
    ] {
        let reply = client.write("PATCH", ITEM, Some(FIRST), body).await;
        failure(&reply, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
    }
    for body in [
        json!({"name":"Local"}),
        json!({"color":[0,1,2]}),
        json!({"name":" ","color":[0,1,2]}),
        json!({"name":"Local","color":[0,256,0]}),
        json!({"name":"Local","color":[0,1,2],"projectId":"bad"}),
        json!({"name":"Local","color":[0,1,2],"description":null}),
    ] {
        let reply = client.write("POST", COLLECTION, None, body).await;
        failure(&reply, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
    }
    let too_long = client
        .write(
            "POST",
            COLLECTION,
            None,
            json!({"name":"X".repeat(65_537),"color":[0,1,2]}),
        )
        .await;
    failure(&too_long, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
    let too_large = client
        .write(
            "POST",
            COLLECTION,
            None,
            json!({"name":"X".repeat(900_000),"color":[0,1,2]}),
        )
        .await;
    failure(
        &too_large,
        StatusCode::PAYLOAD_TOO_LARGE,
        "PAYLOAD_TOO_LARGE",
    );
}

pub async fn create(client: &Client<'_>, project_id: Option<&str>) -> Value {
    let mut body = json!({"name":" Review ","color":[1,2,255]});
    if let Some(id) = project_id {
        body["projectId"] = json!(id);
    }
    let mut created = client.write("POST", COLLECTION, None, body).await;
    assert_eq!(created.status, StatusCode::CREATED);
    let id = data(&created.body, "id");
    let path = format!("{COLLECTION}/{id}");
    assert_eq!(created.headers[LOCATION], path);
    assert_eq!(created.headers[ETAG], FIRST);
    assert_eq!(created.headers[CACHE_CONTROL], "private, no-store");
    let at = data(&created.body, "createdAt");
    assert_eq!(
        created.body,
        json!({"data":{"id":id,"name":"Review","color":[1,2,255],"description":"","projectId":project_id,"revision":"1","createdAt":at,"updatedAt":at}})
    );
    let current = client.get(&path).await;
    assert_eq!(current.headers[ETAG], FIRST);
    assert_eq!(current.body, created.body);
    created.body["data"].take()
}

pub fn label_path(label: &Value) -> String {
    format!("{COLLECTION}/{}", label["id"].as_str().expect("label ID"))
}

async fn edits(client: &Client<'_>, path: &str, project_id: &str) {
    let invalid = client
        .write("PATCH", path, Some(FIRST), json!({"name":"bad\n"}))
        .await;
    failure(&invalid, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
    let changed = client
        .write(
            "PATCH",
            path,
            Some(FIRST),
            json!({"description":"Now","color":[0,1,2]}),
        )
        .await;
    assert_eq!(changed.status, StatusCode::OK);
    assert_eq!(changed.headers[ETAG], SECOND);
    let label = &changed.body["data"];
    assert_eq!(label["revision"], "2");
    assert_eq!(label["projectId"], project_id);
    assert_eq!(label["description"], "Now");
    assert_eq!(label["name"], "Review");
    assert_eq!(label["color"], json!([0, 1, 2]));
    let unchanged = client
        .write("PATCH", path, Some(SECOND), json!({"name":" Review "}))
        .await;
    assert_eq!(unchanged.body, changed.body);
    assert_eq!(unchanged.headers[ETAG], SECOND);
    for method in ["PATCH", "DELETE"] {
        let reply = client
            .write(method, path, Some(FIRST), json!({"name":"Review"}))
            .await;
        failure(&reply, StatusCode::PRECONDITION_FAILED, "STALE_REVISION");
    }
    let deleted = client
        .write("DELETE", path, Some(SECOND), Value::Null)
        .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    assert!(deleted.body.is_null());
    hidden(client, path).await;
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn scopes_labels_and_available_choices_to_real_sessions(pool: DbPool) {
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
    let id = first.rsplit('/').next().expect("project ID");
    let scoped = format!("{COLLECTION}?projectId={id}");
    let available = format!("{first}/available-labels");
    let shared = create(&owner, None).await;
    let local = create(&owner, Some(id)).await;
    let path = label_path(&local);
    let sibling = create(&owner, second.rsplit('/').next()).await;
    hidden(&other, &label_path(&shared)).await;
    create(&other, None).await;
    hidden(&other, &path).await;
    hidden(&owner, ITEM).await;
    for reply in [
        other.get(&scoped).await,
        other.get(&available).await,
        owner.get(AVAILABLE).await,
        other
            .write(
                "POST",
                COLLECTION,
                None,
                json!({"projectId":id,"name":"Local","color":[0,1,2]}),
            )
            .await,
    ] {
        failure(&reply, StatusCode::NOT_FOUND, "ENTITY_NOT_FOUND");
    }
    let shared_only = json!({"items":[shared],"total":1});
    assert_eq!(owner.get(COLLECTION).await.body, shared_only);
    assert_eq!(
        owner.get(&scoped).await.body,
        json!({"items":[local],"total":1})
    );
    assert_eq!(
        owner.get(&format!("{scoped}&offset=1")).await.body,
        json!({"items":[],"total":1})
    );
    let mut choices = [shared, local];
    choices.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
    assert_eq!(
        owner.get(&available).await.body,
        json!({"items":choices,"total":2})
    );
    assert_eq!(
        owner
            .get(&format!("{available}?limit=1&offset=1"))
            .await
            .body,
        json!({"items":[choices[1]],"total":2})
    );
    edits(&owner, &path, id).await;
    assert_eq!(owner.get(&available).await.body, shared_only);
    assert_eq!(owner.get(&scoped).await.body, json!({"items":[],"total":0}));
    let (device, _) = start(&line(&router, &user, false), &user).await;
    preview_after(&device, "deleting a project label").await;

    let deleted = owner
        .write("DELETE", &second, Some(FIRST), Value::Null)
        .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    hidden(&owner, &label_path(&sibling)).await;
    failure(
        &owner.get(&format!("{second}/available-labels")).await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    assert_eq!(owner.get(COLLECTION).await.body, shared_only);
}
