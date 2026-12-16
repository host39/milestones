use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE};
use axum::http::request::Builder;
use axum::http::{HeaderMap, StatusCode};
use http_body_util::BodyExt;
use milestones_database::DbPool;
use milestones_middleware::{Caller, StreamVerifier};
use rsauth::RsAuth;
use rsauth::testing::Fakes;
use serde_json::{Value, json};
use tokio::time::timeout;
use tower::ServiceExt;
use uuid::Uuid;

use crate::resources::{Client, sessions};
use crate::{data, read, request, send, unauthorized};

const PATH: &str = "/api/v1/changes/stream";
const WAIT: Duration = Duration::from_secs(10);

pub async fn anonymous(router: &Router, openapi: &Value) {
    let route = &openapi["paths"][PATH]["get"];
    assert_eq!(route["security"], json!([{"bearerAuth":[]}]));
    assert!(route["responses"]["200"]["content"]["text/event-stream"].is_object());
    for path in [PATH, "/api/v1/changes/stream?token=invalid"] {
        let reply = read(router, path, None).await;
        unauthorized(&reply);
        assert_eq!(reply.headers[CACHE_CONTROL], "private, no-store");
    }
}

pub async fn identity(auth: &RsAuth, fakes: &Fakes, token: &str) {
    let verifier = StreamVerifier::new(auth);
    let mut headers = HeaderMap::new();
    headers.insert(
        AUTHORIZATION,
        format!("Bearer {token}").parse().expect("header"),
    );
    let entry = fakes.store.all_sessions().pop().expect("session");
    let wrong = verifier
        .session(
            Caller {
                user_id: Uuid::nil(),
            },
            headers.clone(),
        )
        .expect("header");
    assert!(!wrong.valid().await);
    let current = verifier
        .session(
            Caller {
                user_id: entry.user_id.as_uuid(),
            },
            headers,
        )
        .expect("header");
    assert!(current.valid().await);
    fakes.clock.set(entry.expires_at);
    assert!(!current.valid().await);
}

pub async fn open(router: &Router, builder: Builder) -> Body {
    let response = router
        .clone()
        .oneshot(builder.body(Body::empty()).expect("GET"))
        .await
        .expect("router");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[CACHE_CONTROL], "private, no-store");
    assert_eq!(response.headers()[CONTENT_TYPE], "text/event-stream");
    assert_eq!(response.headers()["x-accel-buffering"], "no");
    response.into_body()
}

async fn event(body: &mut Body, expected: &str) {
    let frame = timeout(WAIT, body.frame())
        .await
        .expect("event timeout")
        .expect("open stream")
        .expect("SSE frame");
    let bytes = frame.into_data().expect("event data");
    assert_eq!(
        bytes.as_ref(),
        format!("event: cursor\ndata: {expected}\n\n").as_bytes()
    );
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn cursor_events_recheck_access_after_commits(pool: DbPool) {
    let (router, user, root) = sessions(pool).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let other = Client {
        router: &router,
        token: data(&root, "token"),
    };
    let scoped = owner.get("/api/v1/changes/stream?ownerId=other").await;
    assert_eq!(scoped.status, StatusCode::BAD_REQUEST);
    let subscribe = request("GET", PATH).header(AUTHORIZATION, format!("Bearer {}", owner.token));
    let mut body = open(&router, subscribe).await;
    event(&mut body, "0").await;
    for client in [&other, &owner] {
        let goal = client
            .write("POST", "/api/v1/goals", None, json!({"title":"Private"}))
            .await;
        assert_eq!(goal.status, StatusCode::CREATED);
    }
    event(&mut body, "1").await;
    // A change exists, but the body has not yet requested its next event.
    let goal = owner
        .write("POST", "/api/v1/goals", None, json!({"title":"Later"}))
        .await;
    assert_eq!(goal.status, StatusCode::CREATED);
    let logout = request("POST", "/api/auth/logout")
        .header(AUTHORIZATION, format!("Bearer {}", owner.token))
        .body(Body::empty())
        .expect("logout");
    assert_eq!(send(&router, logout).await.status, StatusCode::NO_CONTENT);
    assert!(
        timeout(WAIT, body.frame())
            .await
            .expect("revoked stream")
            .is_none()
    );
    unauthorized(&read(&router, PATH, Some(owner.token)).await);
}
