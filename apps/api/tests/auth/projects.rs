use axum::Router;
use axum::http::StatusCode;
use axum::http::header::{CACHE_CONTROL, ETAG, LOCATION};
use milestones_database::DbPool;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::encrypted::{line, me, start};
use crate::resources::{Client, FIRST, failure, guarded, hidden, sessions};
use crate::sealed::open;
use crate::{data, goals, read, unauthorized};

pub const COLLECTION: &str = "/api/v1/projects";
const ITEM: &str = "/api/v1/projects/018d0000-0000-7000-8000-000000000001";
const TEMPLATE: &str = "/api/v1/projects/{projectId}";
const SECOND: &str = "\"2\"";

pub async fn anonymous(router: &Router, openapi: &Value) {
    guarded(router, openapi, COLLECTION, ITEM, TEMPLATE).await;
    let reply = read(router, &format!("{ITEM}/activity"), None).await;
    unauthorized(&reply);
    assert_eq!(reply.headers[CACHE_CONTROL], "private, no-store");
    assert_eq!(
        openapi["paths"]["/api/v1/projects/{projectId}/activity"]["get"]["security"],
        json!([{"bearerAuth":[]}])
    );
    let collection = &openapi["paths"][COLLECTION];
    let params = collection["get"]["parameters"].as_array().expect("filters");
    assert!(params.iter().all(|param| param["required"] != true));
    let schema = |name: &str| &params.iter().find(|p| p["name"] == name).expect(name)["schema"];
    assert_eq!(schema("limit")["default"], 25);
    assert_eq!(schema("limit")["maximum"], 100);
    assert_eq!(schema("offset")["format"], "int64");
    assert_eq!(schema("offset")["maximum"], u32::MAX);
    assert_eq!(schema("goalId")["format"], "uuid");
    assert!(schema("goalIds").is_object());
    assert_eq!(schema("filter")["maxLength"], 2048);
    for filter in ["archived", "unassigned"] {
        assert_eq!(schema(filter)["default"], false);
    }
    let created = &collection["post"]["responses"]["201"]["headers"];
    assert!(created["Location"].is_object() && created["ETag"].is_object());
    for method in ["patch", "delete"] {
        let route = &openapi["paths"][TEMPLATE][method];
        assert_eq!(route["parameters"][1]["name"], "If-Match");
        assert_eq!(route["parameters"][1]["required"], true);
        for code in ["404", "412", "428"] {
            assert!(route["responses"][code].is_object());
        }
    }
    assert_schemas(&openapi["components"]["schemas"]);
}

fn assert_schemas(schemas: &Value) {
    assert_eq!(
        schemas["CreateProjectRequest"]["required"],
        json!(["title"])
    );
    let patch = &schemas["PatchProjectRequest"];
    assert_eq!(patch["minProperties"], 1);
    assert_eq!(patch["additionalProperties"], false);
    assert_eq!(patch["properties"]["archived"]["type"], "boolean");
    assert_eq!(patch["properties"]["color"]["maxItems"], 3);
    assert_eq!(
        schemas["ProjectStatusDto"]["enum"],
        json!(["open", "inProgress", "completed"])
    );
    let dto = &schemas["ProjectDto"];
    assert_eq!(dto["properties"]["revision"]["type"], "string");
    for (field, format) in [("start", "date"), ("end", "date"), ("goalId", "uuid")] {
        assert!(
            dto["required"]
                .as_array()
                .expect("required")
                .contains(&json!(field))
        );
        for model in [dto, patch, &schemas["CreateProjectRequest"]] {
            let property = &model["properties"][field];
            assert_eq!(property["format"], format, "{field}");
            assert!(
                property["type"]
                    .as_array()
                    .expect("nullable")
                    .contains(&json!("null"))
            );
        }
    }
}

pub async fn invalid(router: &Router, token: &str) {
    let client = Client { router, token };
    let goal = Uuid::now_v7();
    let too_many = (0..51)
        .map(|_| Uuid::now_v7().to_string())
        .collect::<Vec<_>>()
        .join(",");
    for filter in [
        "goalIds=".to_owned(),
        format!("goalIds={goal},"),
        format!("goalIds={goal},{goal}"),
        format!("goalIds={goal}&goalIds={goal}"),
        format!("goalIds={goal}&goalId={goal}"),
        format!("goalIds={goal}&unassigned=true"),
        format!("goalIds={}", Uuid::new_v4()),
        format!("goalIds={too_many}"),
    ] {
        failure(
            &client.get(&format!("{COLLECTION}?{filter}")).await,
            StatusCode::BAD_REQUEST,
            "VALIDATION_ERROR",
        );
    }
    for path in [
        "/api/v1/projects?limit=0",
        "/api/v1/projects?limit=101",
        "/api/v1/projects?offset=4294967296",
        "/api/v1/projects?goalId=no",
        "/api/v1/projects?goalId=018d0000000070008000000000000001",
        "/api/v1/projects?goalId=%7B018d0000-0000-7000-8000-000000000001%7D",
        "/api/v1/projects?goalId=018d0000-0000-7000-8000-000000000001&unassigned=true",
        "/api/v1/projects?archived=1",
        "/api/v1/projects?unassigned=false&unassigned=true",
        "/api/v1/projects?owner=other",
        "/api/v1/projects/invalid",
        "/api/v1/projects/invalid/activity",
        "/api/v1/projects/018d0000-0000-7000-8000-000000000001/activity?limit=0",
        "/api/v1/projects/018d0000-0000-7000-8000-000000000001/activity?ownerId=other",
    ] {
        failure(
            &client.get(path).await,
            StatusCode::BAD_REQUEST,
            "VALIDATION_ERROR",
        );
    }
    for filter in [
        "label:work",
        "has:estimate",
        "end:2028-01-01",
        "due:2028-02-30",
        "goal:%22unclosed",
    ] {
        let reply = client.get(&format!("{COLLECTION}?filter={filter}")).await;
        failure(&reply, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
        assert_eq!(reply.body["field"], "filter");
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
    invalid_bodies(&client).await;
}

async fn invalid_bodies(client: &Client<'_>) {
    for body in [
        json!({}),
        json!(["Title"]),
        json!({"title":null}),
        json!({"revision":"1"}),
        json!({"archived":null}),
        json!({"goalId":42}),
        json!({"goalId":"018d0000000070008000000000000001"}),
        json!({"goalId":"{018d0000-0000-7000-8000-000000000001}"}),
        json!({"status":"in_progress"}),
        json!({"status":{"open":null}}),
        json!({"start":"2027-02-29"}),
        json!({"end":"2028-02-29T00:00:00Z"}),
    ] {
        let reply = client.write("PATCH", ITEM, Some(FIRST), body).await;
        failure(&reply, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
    }
    for body in [
        json!({}),
        json!({"title":" "}),
        json!({"title":"X","owner":"other"}),
        json!({"title":"X","archived":true}),
        json!({"title":"X","status":"open"}),
        json!({"title":"X","goalId":"invalid"}),
        json!({"title":"X","goalId":"018d0000000070008000000000000001"}),
        json!({"title":"X","goalId":"{018d0000-0000-7000-8000-000000000001}"}),
        json!({"title":"X","readme":null}),
        json!({"title":"X","start":"0000-01-01"}),
        json!({"title":"X","start":"2028-02-29","end":"2028-02-28"}),
    ] {
        let reply = client.write("POST", COLLECTION, None, body).await;
        failure(&reply, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
    }
    // An unknown key keeps a request at the exact size boundary off the database.
    let padding = 64 * 1024 - json!({"unknown":""}).to_string().len();
    for (method, path) in [("POST", COLLECTION), ("PATCH", ITEM)] {
        let exact = client
            .write(
                method,
                path,
                Some(FIRST),
                json!({"unknown":"x".repeat(padding)}),
            )
            .await;
        failure(&exact, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
        let reply = client
            .write(
                method,
                path,
                Some(FIRST),
                json!({"unknown":"x".repeat(padding + 1)}),
            )
            .await;
        failure(&reply, StatusCode::PAYLOAD_TOO_LARGE, "PAYLOAD_TOO_LARGE");
    }
}

pub async fn goal(client: &Client<'_>) -> String {
    let reply = client
        .write("POST", goals::COLLECTION, None, json!({"title":"Garden"}))
        .await;
    assert_eq!(reply.status, StatusCode::CREATED);
    data(&reply.body, "id").to_owned()
}

pub async fn create(client: &Client<'_>, goal_id: &str) -> String {
    let input = json!({"title":" Grow ", "goalId":goal_id, "start":"2028-02-29",
        "description":"Spring", "icon":"leaf", "color":[0,127,255], "readme":"# Crops"});
    let created = client.write("POST", COLLECTION, None, input).await;
    assert_eq!(created.status, StatusCode::CREATED);
    let id = data(&created.body, "id");
    let path = format!("{COLLECTION}/{id}");
    let at = data(&created.body, "createdAt");
    assert_eq!(created.headers[LOCATION], path);
    assert_eq!(created.headers[ETAG], FIRST);
    assert_eq!(created.headers[CACHE_CONTROL], "private, no-store");
    assert_eq!(
        created.body,
        json!({"data":{
            "id":id,"goalId":goal_id,"title":"Grow","description":"Spring","icon":"leaf",
            "color":[0,127,255],"readme":"# Crops","start":"2028-02-29","end":null,
            "archived":false,"status":"open","revision":"1","createdAt":at,"updatedAt":at
        }})
    );
    let stored = client.get(&path).await;
    assert_eq!(stored.headers[ETAG], FIRST);
    assert_eq!(stored.body, created.body);
    path
}

async fn unavailable(client: &Client<'_>, path: &str, id: &str) {
    for reply in [
        client
            .write("POST", COLLECTION, None, json!({"goalId":id,"title":"X"}))
            .await,
        client
            .write("PATCH", path, Some(FIRST), json!({"goalId":id}))
            .await,
    ] {
        failure(&reply, StatusCode::NOT_FOUND, "ENTITY_NOT_FOUND");
        assert_eq!(reply.body["details"]["entityName"], "Goal");
    }
    assert_eq!(
        client.get(&format!("{COLLECTION}?goalId={id}")).await.body,
        json!({"items":[],"total":0})
    );
}

async fn detach(client: &Client<'_>, other: &Client<'_>) {
    let goal_id = goal(client).await;
    let path = create(client, &goal_id).await;
    let deleted = client
        .write(
            "DELETE",
            &format!("{}/{goal_id}", goals::COLLECTION),
            Some(FIRST),
            Value::Null,
        )
        .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);

    let history = client.get(&format!("{path}/activity")).await;
    assert_eq!(history.body["total"], 2);
    assert_eq!(history.body["items"][1]["changedFields"], json!(["goalId"]));
    let current = client.get(&path).await;
    assert_eq!(current.status, StatusCode::OK);
    assert_eq!(current.headers[ETAG], SECOND);
    assert_eq!(current.body["data"]["revision"], "2");
    assert_eq!(current.body["data"].get("goalId"), Some(&Value::Null));
    for method in ["PATCH", "DELETE"] {
        let stale = client
            .write(method, &path, Some(FIRST), json!({"goalId":goal_id}))
            .await;
        failure(&stale, StatusCode::PRECONDITION_FAILED, "STALE_REVISION");
    }
    assert_eq!(client.get(&path).await.body, current.body);
    hidden(other, &path).await;
}

async fn edits(client: &Client<'_>, path: &str, goal_id: &str) {
    let invalid = client
        .write("PATCH", path, Some(FIRST), json!({"end":"2028-02-28"}))
        .await;
    failure(&invalid, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
    let manual = client
        .write("PATCH", path, Some(FIRST), json!({"status":"completed"}))
        .await;
    failure(
        &manual,
        StatusCode::UNPROCESSABLE_ENTITY,
        "PROJECT_COMPLETION",
    );
    let changed = client
        .write(
            "PATCH",
            path,
            Some(FIRST),
            json!({"status":"inProgress","end":"2028-03-01","archived":true}),
        )
        .await;
    assert_eq!(changed.headers[ETAG], SECOND);
    assert_eq!(changed.body["data"]["status"], "inProgress");
    assert_eq!(changed.body["data"]["goalId"], goal_id);
    assert_eq!(changed.body["data"]["start"], "2028-02-29");
    assert_eq!(changed.body["data"]["end"], "2028-03-01");
    let same = client
        .write("PATCH", path, Some(SECOND), json!({"title":" Grow "}))
        .await;
    assert_eq!(same.headers[ETAG], SECOND);
    assert_eq!(same.body, changed.body);
    for method in ["PATCH", "DELETE"] {
        let stale = client
            .write(method, path, Some(FIRST), json!({"title":"Grow"}))
            .await;
        failure(&stale, StatusCode::PRECONDITION_FAILED, "STALE_REVISION");
    }
    assert_eq!(
        client.get(COLLECTION).await.body,
        json!({"items":[],"total":0})
    );
    assert_eq!(
        client
            .get(&format!("{COLLECTION}?archived=true&goalId={goal_id}&filter=has:goal+is:open+status:inprogress+start:%3E%3D2028-02-29+due:2028-03-01"))
            .await
            .body,
        json!({"items":[changed.body["data"]],"total":1})
    );
}

async fn clear(client: &Client<'_>, path: &str) {
    let changes = json!({"goalId":null,"start":null,"end":null,"color":null,"archived":false,"status":"open"});
    let cleared = client.write("PATCH", path, Some(SECOND), changes).await;
    assert_eq!(cleared.headers[ETAG], "\"3\"");
    for field in ["goalId", "start", "end", "color"] {
        assert_eq!(cleared.body["data"][field], Value::Null);
    }
    assert_eq!(cleared.body["data"]["readme"], "# Crops");
    assert_eq!(
        client.get("/api/v1/projects?unassigned=true&filter=no:goal+status:todo+-due:%3C2028-03-01+no:start").await.body,
        json!({"items":[cleared.body["data"]],"total":1})
    );
    let second = client
        .write("POST", COLLECTION, None, json!({"title":"Plants"}))
        .await;
    assert_eq!(second.status, StatusCode::CREATED);
    let mut rows = [cleared.body["data"].clone(), second.body["data"].clone()];
    rows.sort_by(|left, right| left["id"].as_str().cmp(&right["id"].as_str()));
    assert_eq!(
        client.get("/api/v1/projects?limit=1&offset=1").await.body,
        json!({"items":[rows[1]],"total":2})
    );
}

async fn cascade(client: &Client<'_>, session: &Value, path: &str) {
    let task = client
        .write(
            "POST",
            &format!("{path}/tasks"),
            Some("\"3\""),
            json!({"title":"Plant seeds"}),
        )
        .await;
    assert_eq!(task.status, StatusCode::CREATED, "{}", task.body);
    let task = data(&task.body, "id");
    assert_eq!(client.get(path).await.headers[ETAG], "\"4\"");
    let deleted = client
        .write("DELETE", path, Some("\"4\""), Value::Null)
        .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    assert!(deleted.body.is_null());
    hidden(client, path).await;
    let space = me(session).id.to_string();
    let page = client
        .get(&format!("/api/v1/sealed/spaces/{space}/records"))
        .await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    let envelope = page.body["items"]
        .as_array()
        .expect("sealed records")
        .iter()
        .find(|row| row["id"] == task && row["kind"] == "work")
        .expect("sealed child tombstone");
    // The work tombstone stays in the account's history. `removed` means the envelope itself left
    // the space, for example when it moved into a shared project.
    assert_eq!(envelope["removed"], false);
    let (_, keys) = start(&line(client.router, session, false), session).await;
    let work = open(&keys, &space, envelope).expect("the owner's device opens the tombstone");
    let record = &work["item"]["record"];
    assert_eq!(record["id"], task);
    assert_eq!(record["owner"], space);
    assert_eq!(record["revision"], 2);
    assert!(record["deleted_at"].is_string(), "{record}");
    assert_eq!(client.get(COLLECTION).await.body["total"], 1);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn scopes_projects_and_links_to_real_sessions(pool: DbPool) {
    let (router, user, root) = sessions(pool).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let other = Client {
        router: &router,
        token: data(&root, "token"),
    };
    let link = goal(&owner).await;
    let path = create(&owner, &link).await;
    hidden(&other, &path).await;
    hidden(&owner, ITEM).await;
    assert_eq!(
        other.get(COLLECTION).await.body,
        json!({"items":[],"total":0})
    );
    unavailable(&owner, &path, &goal(&other).await).await;
    unavailable(&owner, &path, &Uuid::new_v4().to_string()).await;
    let removed = goal(&owner).await;
    let deleted = owner
        .write(
            "DELETE",
            &format!("{}/{removed}", goals::COLLECTION),
            Some(FIRST),
            Value::Null,
        )
        .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    unavailable(&owner, &path, &removed).await;
    edits(&owner, &path, &link).await;
    clear(&owner, &path).await;
    cascade(&owner, &user, &path).await;
    let history = format!("{path}/activity");
    failure(
        &other.get(&history).await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    let page = owner.get(&format!("{history}?offset=1&limit=2")).await;
    assert_eq!(page.status, StatusCode::OK);
    assert_eq!(page.headers[CACHE_CONTROL], "private, no-store");
    assert_eq!(page.body["total"], 5);
    let entries = page.body["items"].as_array().expect("activity");
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["actorUserId"], user["data"]["user"]["id"]);
    assert_eq!(entries[0]["revision"], "2");
    assert_eq!(
        entries[0]["changedFields"],
        json!(["end", "archived", "status"])
    );
    assert_eq!(
        entries[1]["changedFields"],
        json!(["color", "goalId", "start", "end", "archived", "status"])
    );
    let last = owner.get(&format!("{history}?offset=4")).await;
    assert_eq!(last.body["items"][0]["action"], "deleted");
    detach(&owner, &other).await;
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn selected_goals_return_one_private_project_page(pool: DbPool) {
    let (router, user, admin) = sessions(pool).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let other = Client {
        router: &router,
        token: data(&admin, "token"),
    };
    let first = goal(&owner).await;
    let second = goal(&owner).await;
    let private = goal(&other).await;
    let one = create(&owner, &first).await;
    let two = create(&owner, &second).await;
    create(&owner, &goal(&owner).await).await;
    create(&other, &private).await;
    let mut ids = vec![second, first, private.clone()];
    ids.extend((0..47).map(|_| Uuid::now_v7().to_string()));
    let path = format!("{COLLECTION}?goalIds={}&unassigned=false", ids.join(","));
    let all = owner.get(&path).await;
    assert_eq!(all.status, StatusCode::OK);
    assert_eq!(all.headers[CACHE_CONTROL], "private, no-store");
    assert_eq!(all.body["total"], 2);
    let mut expected = [one.as_str(), two.as_str()];
    expected.sort_unstable();
    let rows = all.body["items"].as_array().unwrap();
    assert_eq!(rows.len(), expected.len());
    for (row, path) in rows.iter().zip(expected) {
        assert_eq!(row, &owner.get(path).await.body["data"]);
    }
    let filtered =
        format!("{path}&filter=goal:%22No,%20match%22,%22Garden%22+-status:inprogress,done");
    let page = owner.get(&format!("{filtered}&limit=1&offset=1")).await;
    assert_eq!(page.body, json!({"items":[all.body["items"][1]],"total":2}));
    assert_eq!(
        owner
            .get(&format!("{filtered}&limit=1&offset=2"))
            .await
            .body,
        json!({"items":[],"total":2})
    );
    let archived = owner
        .write("PATCH", &two, Some(FIRST), json!({"archived":true}))
        .await;
    assert_eq!(archived.status, StatusCode::OK);
    assert_eq!(owner.get(&path).await.body["total"], 1);
    assert_eq!(
        owner.get(&format!("{path}&archived=true")).await.body,
        json!({"items":[archived.body["data"]],"total":1})
    );
    for id in [private, Uuid::now_v7().to_string()] {
        let hidden = owner.get(&format!("{COLLECTION}?goalIds={id}")).await;
        assert_eq!(hidden.status, StatusCode::OK);
        assert_eq!(hidden.body, json!({"items":[],"total":0}));
    }
}
