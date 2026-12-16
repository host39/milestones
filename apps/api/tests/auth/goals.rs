use axum::Router;
use axum::body::Body;
use axum::http::StatusCode;
use axum::http::header::{
    ACCESS_CONTROL_EXPOSE_HEADERS, AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE, ETAG, IF_MATCH,
    LOCATION, ORIGIN,
};
use jiff::Timestamp;
use milestones_database::{DbPool, operations::migrate};
use milestones_middleware::REQUEST_ID_HEADER;
use rsauth::opaque::generate_setup;
use rsauth::ports::{RandomTokens, TokenIssuer};
use rsauth::{AuthConfig, NamesConfig, RsAuth, Signups};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{Reply, app, data, read, register, request, send, unauthorized};

pub const COLLECTION: &str = "/api/v1/goals";
const ITEM: &str = "/api/v1/goals/018d0000-0000-7000-8000-000000000001";
const FIRST: &str = "\"1\"";

pub async fn anonymous(router: &Router, openapi: &Value) {
    for (path, methods) in [
        (COLLECTION, &["get", "post"][..]),
        (ITEM, &["get", "patch", "delete"][..]),
    ] {
        let template = if path == ITEM {
            "/api/v1/goals/{goalId}"
        } else {
            path
        };
        for method in methods {
            assert_eq!(
                openapi["paths"][template][method]["security"],
                json!([{"bearerAuth":[]}])
            );
            let req = request(&method.to_uppercase(), path)
                .body(Body::empty())
                .expect("request");
            let reply = send(router, req).await;
            unauthorized(&reply);
            assert_eq!(reply.headers[CACHE_CONTROL], "private, no-store");
        }
    }
    assert_openapi(openapi);
}

fn assert_openapi(openapi: &Value) {
    let collection = &openapi["paths"][COLLECTION];
    let params = &collection["get"]["parameters"];
    assert_eq!(params[0]["name"], "limit");
    assert_eq!(params[0]["schema"]["default"], 25);
    assert_eq!(params[0]["schema"]["minimum"], 1);
    assert_eq!(params[0]["schema"]["maximum"], 100);
    assert_eq!(params[1]["name"], "offset");
    assert_eq!(params[1]["schema"]["default"], 0);
    let created = &collection["post"]["responses"]["201"]["headers"];
    assert!(created["Location"].is_object() && created["ETag"].is_object());
    let item = &openapi["paths"]["/api/v1/goals/{goalId}"];
    for method in ["patch", "delete"] {
        let header = &item[method]["parameters"][1];
        assert_eq!(header["name"], "If-Match");
        assert_eq!(header["required"], true);
        assert!(item[method]["responses"]["428"].is_object());
    }
    assert!(item["patch"]["requestBody"]["content"]["application/json"].is_object());
    let schemas = &openapi["components"]["schemas"];
    let patch = &schemas["PatchGoalRequest"];
    assert_eq!(patch["minProperties"], 1);
    assert_eq!(patch["additionalProperties"], false);
    assert_eq!(patch["properties"]["icon"]["type"], "string");
    assert_eq!(patch["properties"]["color"]["minItems"], 3);
    assert_eq!(
        schemas["GoalDto"]["properties"]["revision"]["type"],
        "string"
    );
    assert_eq!(schemas["CreateGoalRequest"]["required"], json!(["title"]));
    for (name, schema) in [
        ("offset", &params[1]["schema"]),
        ("GoalDto.order", &schemas["GoalDto"]["properties"]["order"]),
        (
            "CreateGoalRequest.order",
            &schemas["CreateGoalRequest"]["properties"]["order"],
        ),
        ("PatchGoalRequest.order", &patch["properties"]["order"]),
    ] {
        assert_eq!(schema["type"], "integer", "{name}");
        assert_eq!(schema["format"], "int64", "{name}");
        assert_eq!(schema["minimum"], 0, "{name}");
        assert_eq!(schema["maximum"], u32::MAX, "{name}");
    }
}

struct Client<'a> {
    router: &'a Router,
    token: &'a str,
}

impl Client<'_> {
    async fn get(&self, path: &str) -> Reply {
        read(self.router, path, Some(self.token)).await
    }

    async fn write(&self, method: &str, path: &str, tag: Option<&str>, body: Value) -> Reply {
        let mut req = request(method, path)
            .header(AUTHORIZATION, format!("Bearer {}", self.token))
            .header(ORIGIN, "http://localhost:4000");
        if let Some(tag) = tag {
            req = req.header(IF_MATCH, tag);
        }
        let body = if method == "DELETE" {
            Body::empty()
        } else {
            req = req.header(CONTENT_TYPE, "application/json");
            Body::from(body.to_string())
        };
        send(self.router, req.body(body).expect("request")).await
    }
}

fn failure(reply: &Reply, status: StatusCode, code: &str) {
    assert_eq!(reply.status, status);
    assert_eq!(reply.body["code"], code);
    assert_eq!(
        reply.body["requestId"],
        reply.headers[REQUEST_ID_HEADER]
            .to_str()
            .expect("request ID")
    );
}

pub async fn invalid(router: &Router, token: &str) {
    let client = Client { router, token };
    for path in [
        "/api/v1/goals?limit=0",
        "/api/v1/goals?limit=101",
        "/api/v1/goals?offset=-1",
        "/api/v1/goals?limit=1&limit=2",
        "/api/v1/goals?owner=other",
        "/api/v1/goals/invalid",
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
        json!(["Title"]),
        json!({"title":null}),
        json!({"title":"Goal","owner":"other"}),
        json!({"order":null}),
    ] {
        let reply = client.write("PATCH", ITEM, Some(FIRST), body).await;
        failure(&reply, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
    }
    for body in [
        json!({}),
        json!({"title":" "}),
        json!({"title":"Hello","id":"mine"}),
        json!({"title":"Goal","description":null}),
    ] {
        let reply = client.write("POST", COLLECTION, None, body).await;
        failure(&reply, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
    }
    let reply = client
        .write(
            "POST",
            COLLECTION,
            None,
            json!({"title":"Goal","description":"x".repeat(65536)}),
        )
        .await;
    failure(&reply, StatusCode::PAYLOAD_TOO_LARGE, "PAYLOAD_TOO_LARGE");
}

async fn hidden(client: &Client<'_>, path: &str) {
    for reply in [
        client.get(path).await,
        client
            .write("PATCH", path, Some(FIRST), json!({"title":"New name"}))
            .await,
        client.write("DELETE", path, Some(FIRST), Value::Null).await,
    ] {
        failure(&reply, StatusCode::NOT_FOUND, "ENTITY_NOT_FOUND");
    }
}

async fn create(client: &Client<'_>) -> String {
    let created = client
        .write("POST", COLLECTION, None, json!({"title":" Garden "}))
        .await;
    assert_eq!(created.status, StatusCode::CREATED);
    let id = data(&created.body, "id");
    assert_eq!(Uuid::parse_str(id).expect("ID").get_version_num(), 7);
    let path = format!("{COLLECTION}/{id}");
    assert_eq!(created.headers[LOCATION], path);
    assert_eq!(created.headers[ETAG], FIRST);
    assert_eq!(created.headers[CACHE_CONTROL], "private, no-store");
    let exposed = created.headers[ACCESS_CONTROL_EXPOSE_HEADERS]
        .to_str()
        .expect("CORS");
    for field in [ETAG, LOCATION, REQUEST_ID_HEADER] {
        assert!(
            exposed
                .split(',')
                .any(|header| header.trim().eq_ignore_ascii_case(field.as_str()))
        );
    }
    let at = data(&created.body, "createdAt");
    assert!(at.ends_with('Z') && at.parse::<Timestamp>().is_ok());
    assert_eq!(
        created.body,
        json!({"data":{"id":id,"title":"Garden","description":"","icon":"","color":null,"order":0,"revision":"1","createdAt":at,"updatedAt":at}})
    );
    let current = client.get(&path).await;
    assert_eq!(current.status, StatusCode::OK);
    assert_eq!(current.headers[ETAG], FIRST);
    assert_eq!(current.body, created.body);
    path
}

async fn edits(client: &Client<'_>, path: &str) {
    let changes =
        json!({"description":"Grow tomatoes","icon":"leaf","color":[0,127,255],"order":3});
    let changed = client.write("PATCH", path, Some(FIRST), changes).await;
    assert_eq!(changed.status, StatusCode::OK);
    assert_eq!(changed.headers[ETAG], "\"2\"");
    assert_eq!(changed.body["data"]["title"], "Garden");
    assert_eq!(changed.body["data"]["color"], json!([0, 127, 255]));
    assert_eq!(changed.body["data"]["revision"], "2");
    let unchanged = client
        .write("PATCH", path, Some("\"2\""), json!({"title":" Garden "}))
        .await;
    assert_eq!(unchanged.body, changed.body);
    assert_eq!(unchanged.headers[ETAG], "\"2\"");
    for method in ["PATCH", "DELETE"] {
        let stale = client
            .write(method, path, Some(FIRST), json!({"title":"Garden"}))
            .await;
        failure(&stale, StatusCode::PRECONDITION_FAILED, "STALE_REVISION");
    }
    let clear = client
        .write("PATCH", path, Some("\"2\""), json!({"color":null}))
        .await;
    assert_eq!(clear.headers[ETAG], "\"3\"");
    assert_eq!(clear.body["data"]["color"], Value::Null);
    assert_eq!(clear.body["data"]["icon"], "leaf");
    assert_eq!(clear.body["data"]["description"], "Grow tomatoes");
    assert_eq!(clear.body["data"]["order"], 3);
    assert_eq!(client.get(path).await.body, clear.body);
}

async fn competing_writes(client: &Client<'_>, path: &str) {
    let (left, right) = tokio::join!(
        client.write("PATCH", path, Some("\"3\""), json!({"title":"Left"})),
        client.write("PATCH", path, Some("\"3\""), json!({"title":"Right"})),
    );
    let (winner, loser) = if left.status == StatusCode::OK {
        (left, right)
    } else {
        (right, left)
    };
    assert_eq!(winner.status, StatusCode::OK);
    assert_eq!(winner.headers[ETAG], "\"4\"");
    failure(&loser, StatusCode::PRECONDITION_FAILED, "STALE_REVISION");
    assert_eq!(client.get(path).await.body, winner.body);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn scopes_goals_and_conditional_writes_to_real_sessions(pool: DbPool) {
    let setup = RandomTokens.issue().0;
    let name_key = RandomTokens.issue().0;
    let config = AuthConfig::builder()
        .setup_token(setup.expose())
        .opaque_setup(generate_setup())
        .names(NamesConfig::new(name_key.expose()).expect("name key"))
        .registration(Signups::Open)
        .build()
        .expect("provider configuration");
    migrate::run(&pool).await.expect("migrate database");
    let auth = RsAuth::builder()
        .pool(pool.clone())
        .config(config)
        .build()
        .await
        .expect("provider");
    let router = app(pool, &auth);
    let root = register(&router, "root", Some(setup.expose())).await;
    let user = register(&router, "gardener", None).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let other = Client {
        router: &router,
        token: data(&root, "token"),
    };
    let path = create(&owner).await;
    hidden(&other, &path).await;
    hidden(&owner, ITEM).await;
    assert_eq!(
        other.get(COLLECTION).await.body,
        json!({"items":[],"total":0})
    );
    edits(&owner, &path).await;
    let second = owner
        .write(
            "POST",
            COLLECTION,
            None,
            json!({"title":"Plants","order":1,"color":[1,2,3]}),
        )
        .await;
    assert_eq!(second.status, StatusCode::CREATED);
    let page = owner.get("/api/v1/goals?limit=1&offset=1").await;
    assert_eq!(
        page.body,
        json!({"items":[owner.get(&path).await.body["data"]],"total":2})
    );
    competing_writes(&owner, &path).await;
    let deleted = owner
        .write("DELETE", &path, Some("\"4\""), Value::Null)
        .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    assert!(deleted.body.is_null());
    hidden(&owner, &path).await;
    assert_eq!(
        owner.get(COLLECTION).await.body,
        json!({"items":[second.body["data"]],"total":1})
    );
}
