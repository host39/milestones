//! Browser transport over the official RSAuth router and its in-memory identity verifier.
use axum::Router;
use axum::http::StatusCode;
use axum::http::header::{AUTHORIZATION, COOKIE, ORIGIN, SET_COOKIE};
use milestones_database::{DbPool, operations::migrate};
use rsauth::opaque::generate_setup;
use rsauth::ports::{RandomTokens, TokenIssuer};
use rsauth::testing::{FAKE_ISSUER, FakeVerifier, Fakes};
use rsauth::{AuthConfig, AuthMethod, EncryptionConfig, OidcConfig, RsAuth, bind_to_server};
use serde_json::json;

use crate::browser::{
    LOGOUT, PROFILE, SITE, SPACES, browser_with, empty, post, register, session, submit,
    unreachable,
};
use crate::{read, request};

const SESSION: &str = "/web/api/auth/oidc/session";
const NONCE: &str = "disposable-oidc-nonce";
const TOKEN: &str = "test-identity";

fn issuer() -> OidcConfig {
    OidcConfig::builder(FAKE_ISSUER, "milestones")
        .name("Example SSO")
        .build()
        .expect("issuer")
}

async fn app() -> (Router, String, Fakes) {
    let setup = RandomTokens.issue().0;
    let config = AuthConfig::builder()
        .encryption(
            rsauth::EncryptionConfig::new(rsauth::testing::Fakes::ENCRYPTION_KEY)
                .expect("test encryption key"),
        )
        .public_url(SITE)
        .setup_token(setup.expose())
        .opaque_setup(Fakes::SETUP)
        .methods(vec![AuthMethod::Password, AuthMethod::Oidc])
        .oidc(issuer())
        .build()
        .expect("two sign-in methods");
    let fakes = Fakes::new();
    // Sharing the administrator's username must not grant access to that account.
    fakes.oidc.accept(
        TOKEN,
        FakeVerifier::openid(
            "different-subject",
            Some("root"),
            None,
            &bind_to_server(SITE, NONCE).expect("valid server URL"),
        ),
    );
    let router = browser_with(unreachable(), config, &fakes).await;
    (router, setup.expose().to_owned(), fakes)
}

#[tokio::test]
async fn browser_exchanges_once_without_linking_the_password_account() {
    let (router, setup, _) = app().await;
    let metadata = read(&router, "/web/api/auth/setup", None).await;
    assert_eq!(
        metadata.body["data"]["oidc"],
        json!({
            "issuer": FAKE_ISSUER, "clientId": "milestones", "name": "Example SSO"
        })
    );
    let registered = register(&router, &setup).await;
    assert_eq!(registered.status, StatusCode::CREATED);
    let (admin, _) = session(&registered);
    let input = json!({"idToken":TOKEN,"nonce":NONCE});
    let signed = submit(&router, post(SESSION), input.clone()).await;
    assert_eq!(signed.status, StatusCode::OK);
    let (cookie, _) = session(&signed);
    assert!(!signed.body.to_string().contains(TOKEN));
    assert!(!signed.body.to_string().contains(NONCE));
    let user = &signed.body["data"]["user"];
    assert_ne!(user["id"], registered.body["data"]["user"]["id"]);
    assert_eq!(user["pending"], true);
    let profile = empty(&router, request("GET", PROFILE).header(COOKIE, cookie)).await;
    assert_eq!(profile.body["data"]["id"], user["id"]);
    let planning = empty(
        &router,
        request("GET", &format!("/web{SPACES}")).header(COOKIE, cookie),
    )
    .await;
    assert_eq!(planning.status, StatusCode::FORBIDDEN);
    assert_eq!(planning.body["code"], "ACCOUNT_PENDING");

    let repeated = submit(&router, post(SESSION), input).await;
    assert_eq!(repeated.status, StatusCode::UNAUTHORIZED);
    assert!(!repeated.headers.contains_key(SET_COOKIE));
    assert_eq!(
        empty(&router, post(LOGOUT).header(COOKIE, cookie))
            .await
            .status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        empty(&router, request("GET", PROFILE).header(COOKIE, cookie))
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        empty(&router, request("GET", PROFILE).header(COOKIE, admin))
            .await
            .status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn browser_requires_exact_route_intent_and_verified_nonce() {
    let (router, _, fakes) = app().await;
    let input = json!({"idToken":TOKEN,"nonce":NONCE});
    for builder in [
        request("GET", SESSION),
        post("/web/api/auth/oidc/session/"),
        post("/web/api/auth/oidc/setup"),
        post("/web/api/auth/oidc/start"),
    ] {
        let denied = empty(&router, builder).await;
        assert_eq!(denied.status, StatusCode::NOT_FOUND);
        assert!(!denied.headers.contains_key(SET_COOKIE));
    }
    for builder in [
        request("POST", SESSION).header(ORIGIN, SITE),
        post(SESSION).header("sec-fetch-site", "cross-site"),
    ] {
        let denied = submit(&router, builder, input.clone()).await;
        assert_eq!(denied.status, StatusCode::FORBIDDEN);
        assert!(!denied.headers.contains_key(SET_COOKIE));
    }
    let denied = submit(
        &router,
        post(SESSION).header(AUTHORIZATION, "Bearer unused"),
        input,
    )
    .await;
    assert_eq!(denied.status, StatusCode::UNAUTHORIZED);
    assert_eq!(fakes.oidc.calls(), 0);
    let mismatch = submit(
        &router,
        post(SESSION),
        json!({"idToken":TOKEN,"nonce":"different"}),
    )
    .await;
    assert_eq!(mismatch.status, StatusCode::UNAUTHORIZED);
    assert!(!mismatch.headers.contains_key(SET_COOKIE));
    assert_eq!(fakes.oidc.calls(), 1);
    assert!(fakes.store.all_sessions().is_empty());
}

async fn replica(pool: &DbPool, config: &AuthConfig, fakes: &Fakes) -> Router {
    let auth = RsAuth::builder()
        .pool(pool.clone())
        .config(config.clone())
        .oidc_verifier(fakes.oidc.clone())
        .build()
        .await
        .expect("Postgres provider");
    crate::app(pool.clone(), &auth)
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn postgres_shares_subject_and_single_use_exchange_across_replicas(pool: DbPool) {
    const PATH: &str = "/api/auth/oidc/session";
    migrate::prepare(&pool, true)
        .await
        .expect("migrate database");
    let setup = RandomTokens.issue().0;
    let key = RandomTokens.issue().0;
    let config = AuthConfig::builder()
        .encryption(
            rsauth::EncryptionConfig::new(rsauth::testing::Fakes::ENCRYPTION_KEY)
                .expect("test encryption key"),
        )
        .public_url(SITE)
        .setup_token(setup.expose())
        .opaque_setup(generate_setup())
        .encryption(EncryptionConfig::new(key.expose()).expect("encryption key"))
        .methods(vec![AuthMethod::Password, AuthMethod::Oidc])
        .oidc(issuer())
        .build()
        .expect("configuration");
    let fakes = Fakes::new();
    for (token, name, nonce) in [
        (TOKEN, "first", NONCE),
        ("another-test-identity", "later", "second-nonce"),
    ] {
        fakes.oidc.accept(
            token,
            FakeVerifier::openid(
                "same-subject",
                Some(name),
                None,
                &bind_to_server(SITE, nonce).expect("valid server URL"),
            ),
        );
    }
    let first = replica(&pool, &config, &fakes).await;
    let second = replica(&pool, &config, &fakes).await;
    let input = json!({"idToken":TOKEN,"nonce":NONCE});
    let signed = crate::post(&first, PATH, input.clone(), StatusCode::OK).await;
    assert_eq!(signed["data"]["user"]["pending"], true);
    let profile = read(&second, crate::ME, Some(crate::data(&signed, "token"))).await;
    assert_eq!(profile.body["data"]["id"], signed["data"]["user"]["id"]);
    crate::post(&second, PATH, input, StatusCode::UNAUTHORIZED).await;
    let next = crate::post(
        &second,
        PATH,
        json!({"idToken":"another-test-identity","nonce":"second-nonce"}),
        StatusCode::OK,
    )
    .await;
    assert_eq!(next["data"]["user"]["id"], signed["data"]["user"]["id"]);
}
