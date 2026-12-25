use std::net::SocketAddr;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::StatusCode;
use axum::http::header::{AUTHORIZATION, CONTENT_TYPE, COOKIE, ORIGIN, SET_COOKIE};
use axum::http::request::Builder;
use rsauth::testing::Fakes;
use rsauth::{AuthConfig, AuthMethod, ForwardConfig};
use serde_json::json;

use crate::browser::{OWNER, PROFILE, browser_with, empty, post, session, unreachable};
use crate::{request, send, unauthorized};

const SESSION: &str = "/web/api/auth/forward/session";
const SETUP: &str = "/web/api/auth/forward/setup";
const TOKEN: &str = "test-only-forward-setup-token";
const PROXY: [u8; 4] = [192, 0, 2, 10];
const DIRECT: [u8; 4] = [192, 0, 2, 11];

fn peer(builder: Builder, address: [u8; 4]) -> Builder {
    builder.extension(ConnectInfo(SocketAddr::from((address, 3000))))
}

fn asserted(path: &str, address: [u8; 4]) -> Builder {
    peer(post(path), address).header("remote-user", "scheduler")
}

#[tokio::test]
async fn forward_sign_in_is_browser_only_and_binds_setup_to_the_cookie_account() {
    let fakes = Fakes::new();
    let config = ForwardConfig::builder(
        "authelia",
        vec!["192.0.2.10".parse().expect("proxy address")],
    )
    .build()
    .expect("forward config");
    let router = browser_with(
        unreachable(),
        AuthConfig::builder()
            .encryption(
                rsauth::EncryptionConfig::new(rsauth::testing::Fakes::ENCRYPTION_KEY)
                    .expect("test encryption key"),
            )
            .public_url(crate::SERVER)
            .methods(vec![AuthMethod::Forward])
            .forward(config)
            .setup_token(TOKEN)
            .build()
            .expect("auth config"),
        &fakes,
    )
    .await;

    for denied in [
        asserted(SESSION, DIRECT).header("x-forwarded-for", "192.0.2.10"),
        post(SESSION).header("remote-user", "scheduler"),
        asserted(SESSION, PROXY).header("remote-user", "second"),
        asserted(SESSION, PROXY).header(AUTHORIZATION, "Bearer inappropriate"),
    ] {
        let reply = empty(&router, denied).await;
        unauthorized(&reply);
        assert!(!reply.headers.contains_key(SET_COOKIE));
    }
    let cross_site = empty(
        &router,
        peer(request("POST", SESSION), PROXY)
            .header(ORIGIN, "https://other.example.com")
            .header("x-milestones-csrf", "1")
            .header("remote-user", "scheduler"),
    )
    .await;
    assert_eq!(cross_site.status, StatusCode::FORBIDDEN);
    for path in ["/api/auth/forward/session", "/api/auth/forward/setup"] {
        let reply = empty(&router, asserted(path, PROXY)).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND);
        assert!(!reply.headers.contains_key(SET_COOKIE));
    }
    unauthorized(
        &empty(
            &router,
            peer(request("GET", PROFILE), PROXY).header("remote-user", "scheduler"),
        )
        .await,
    );
    assert!(fakes.store.all_users().is_empty());

    let signed = empty(
        &router,
        asserted(SESSION, PROXY)
            .header("remote-name", "Project Scheduler")
            .header("remote-email", "scheduler@example.com")
            .header("remote-groups", "administrator"),
    )
    .await;
    assert_eq!(signed.status, StatusCode::OK);
    let (cookie, _) = session(&signed);
    let user = &signed.body["data"]["user"];
    let owner = user["id"].as_str().expect("user ID");
    assert_eq!(user["displayName"], "Project Scheduler");
    assert_eq!(user["role"], "user");
    assert_eq!(user["pending"], true);
    assert!(user["email"].is_null());

    let claim = |account: &str, setup_token: &str| {
        post(SETUP)
            .header(COOKIE, cookie)
            .header(OWNER, account)
            .header(CONTENT_TYPE, "application/json")
            .body(Body::from(json!({ "setupToken": setup_token }).to_string()))
            .expect("request")
    };
    let other = uuid::Uuid::now_v7().to_string();
    let wrong_owner = send(&router, claim(&other, TOKEN)).await;
    assert_eq!(wrong_owner.status, StatusCode::PRECONDITION_FAILED);
    assert_eq!(wrong_owner.body["code"], "ACCOUNT_CHANGED");
    let wrong_token = send(&router, claim(owner, "wrong-token")).await;
    assert_eq!(wrong_token.status, StatusCode::FORBIDDEN);
    let approved = send(&router, claim(owner, TOKEN)).await;
    assert_eq!(approved.status, StatusCode::OK);
    assert_eq!(approved.body["data"]["id"], owner);
    assert_eq!(approved.body["data"]["role"], "administrator");
    assert_eq!(approved.body["data"]["pending"], false);
    assert!(!approved.headers.contains_key(SET_COOKIE));

    let account = empty(&router, request("GET", PROFILE).header(COOKIE, cookie)).await;
    assert_eq!(account.status, StatusCode::OK);
    assert_eq!(account.body["data"]["id"], owner);
    let logout = empty(&router, post("/web/api/auth/logout").header(COOKIE, cookie)).await;
    assert_eq!(logout.status, StatusCode::NO_CONTENT);
    unauthorized(&empty(&router, request("GET", PROFILE).header(COOKIE, cookie)).await);
}

#[tokio::test]
async fn forward_sign_in_is_absent_by_default() {
    let (router, _, _) = crate::browser::browser(false).await;
    for path in [SESSION, SETUP] {
        let reply = empty(&router, asserted(path, PROXY)).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND);
        assert!(!reply.headers.contains_key(SET_COOKIE));
    }
}
