use axum::Router;
use axum::body::Body;
use axum::http::StatusCode;
use axum::http::header::{AUTHORIZATION, CACHE_CONTROL};
use milestones_database::DbPool;
use serde_json::{Value, json};

use crate::resources::{Client, FIRST, failure, sessions};
use crate::tasks::{create_item, project};
use crate::{data, read, request, send, unauthorized};

const PATH: &str = "/api/v1/search";

pub async fn anonymous(router: &Router, openapi: &Value) {
    let route = &openapi["paths"][PATH]["get"];
    assert_eq!(route["security"], json!([{"bearerAuth":[]}]));
    assert_eq!(route["operationId"], "search");
    assert!(
        route["parameters"]
            .as_array()
            .expect("parameters")
            .iter()
            .any(|param| {
                param["name"] == "q" && param["in"] == "query" && param["required"] == true
            })
    );
    for code in ["200", "400", "401", "403", "412", "500"] {
        assert!(route["responses"][code].is_object());
    }
    let reply = read(router, PATH, None).await;
    unauthorized(&reply);
    assert_eq!(reply.headers[CACHE_CONTROL], "private, no-store");
}

pub async fn invalid(router: &Router, token: &str) {
    let client = Client { router, token };
    for query in [
        "",
        "q=",
        "q=++",
        "q=%00",
        "q=%2A%22",
        "q=a&q=b",
        "q=a&limit=0",
        "q=a&limit=101",
        "q=a&offset=-1",
        "q=a&ownerId=other",
        "q=a+b+c+d+e+f+g+h+i",
    ] {
        let reply = client.get(&format!("{PATH}?{query}")).await;
        failure(&reply, StatusCode::BAD_REQUEST, "VALIDATION_ERROR");
        assert_eq!(reply.headers[CACHE_CONTROL], "private, no-store");
    }
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn search_returns_only_the_callers_matching_targets(pool: DbPool) {
    let (router, user, root) = sessions(pool).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let other = Client {
        router: &router,
        token: data(&root, "token"),
    };
    let goal = owner
        .write(
            "POST",
            "/api/v1/goals",
            None,
            json!({"title":"Garden plans"}),
        )
        .await;
    assert_eq!(goal.status, StatusCode::CREATED);
    let parent = project(&owner).await;
    let (_, item) = create_item(
        &owner,
        &format!("{parent}/tasks"),
        FIRST,
        json!({"title":"Café","description":"Garden"}),
    )
    .await;
    let project_id = data(&item, "projectId");
    let task = json!({"kind":"task","projectId":project_id,"id":data(&item, "id"),"title":"Café","revision":"1"});
    let wrong_account = request("GET", "/api/v1/search?q=GAR")
        .header(AUTHORIZATION, format!("Bearer {}", owner.token))
        .header("X-Milestones-Owner", "018d0000-0000-7000-8000-000000000001")
        .body(Body::empty())
        .expect("search request");
    let rejected = send(&router, wrong_account).await;
    failure(
        &rejected,
        StatusCode::PRECONDITION_FAILED,
        "ACCOUNT_CHANGED",
    );
    assert!(rejected.body.get("items").is_none());
    let reply = owner.get("/api/v1/search?q=GAR").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.headers[CACHE_CONTROL], "private, no-store");
    assert_eq!(
        reply.body,
        json!({"items":[
            {"kind":"goal","id":data(&goal.body, "id"),"title":"Garden plans","revision":"1"},
            {"kind":"project","id":project_id,"title":"Garden","revision":"2"},
            task
        ],"total":3})
    );
    assert_eq!(
        owner.get("/api/v1/search?q=cafe+gard").await.body,
        json!({"items":[task],"total":1})
    );
    assert_eq!(
        owner
            .get("/api/v1/search?q=gar&limit=1&offset=3")
            .await
            .body,
        json!({"items":[],"total":3})
    );
    assert_eq!(
        other.get("/api/v1/search?q=gar").await.body,
        json!({"items":[],"total":0})
    );
}
