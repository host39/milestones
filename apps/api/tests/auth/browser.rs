use std::io::{self, Write};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::ConnectInfo;
use axum::http::StatusCode;
use axum::http::header::{
    ACCESS_CONTROL_ALLOW_ORIGIN, AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE, COOKIE, ORIGIN,
    RETRY_AFTER, SET_COOKIE,
};
use axum::http::request::Builder;
use futures_util::FutureExt;
use milestones_api::{AppDependencies, create_app};
use milestones_database::{DbPool, operations::migrate, repositories::KeyWrites};
use milestones_middleware::REQUEST_ID_HEADER;
use rsauth::opaque::{Login, Registration, generate_setup};
use rsauth::ports::{RandomTokens, ShaDigest, TokenIssuer};
use rsauth::testing::{FakeKeys, FakeOpaque, Fakes, MemoryStore};
use rsauth::vault::{Identity, OsRandom};
use rsauth::{
    AuthConfig, EncryptionConfig, MfaConfig, Role, RsAuth, Signups, WebAuthnConfig, base64url,
    bind_to_server,
};
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use tokio::sync::oneshot;

use crate::resources::raw_sessions_with_config;
use crate::{ME, PASSWORD, Reply, config, data, read, request, send, stream, unauthorized};

const OWNER: &str = "X-Milestones-Owner";
const SITE: &str = crate::SERVER;
const CSRF: &str = "x-milestones-csrf";
const PROFILE: &str = "/web/api/auth/me";
const LOGOUT: &str = "/web/api/auth/logout";
const LOGIN: &str = "/web/api/auth/opaque/login/start";
const LOGIN_FINISH: &str = "/web/api/auth/opaque/login/finish";
const PASSWORD_START: &str = "/web/api/auth/opaque/password/start";
const PASSWORD_FINISH: &str = "/web/api/auth/opaque/password/finish";
const MALFORMED_CHANGES: &str = "/web/api/v1/changes?ownerId=other";
const SPACES: &str = "/api/v1/sealed/spaces";
const ACCOUNTS: &str = "/web/api/admin/users";

async fn browser(mfa: bool) -> (Router, String, Arc<MemoryStore>) {
    browser_on(unreachable(), mfa).await
}

/// The accounts are in memory. A signed-in request still asks the database if its account is
/// encrypted.
async fn migrated(db: DbPool) -> (Router, String, Arc<MemoryStore>) {
    migrate::prepare(&db, true).await.expect("migrate");
    browser_on(db, false).await
}

pub fn unreachable() -> DbPool {
    DbPool::connect_lazy("postgres://postgres:test@127.0.0.1:1/test").expect("test pool")
}

async fn browser_on(db: DbPool, mfa: bool) -> (Router, String, Arc<MemoryStore>) {
    let setup = RandomTokens.issue().0;
    let mut builder = AuthConfig::builder()
        .encryption(
            rsauth::EncryptionConfig::new(rsauth::testing::Fakes::ENCRYPTION_KEY)
                .expect("test encryption key"),
        )
        .public_url(SITE)
        .setup_token(setup.expose())
        .opaque_setup(Fakes::SETUP);
    if mfa {
        let key = RandomTokens.issue().0;
        let relying_party = WebAuthnConfig::builder("app.example.org", vec![SITE.to_owned()])
            .build()
            .expect("test relying party");
        builder = builder.mfa(
            MfaConfig::builder(key.expose())
                .required_roles(vec![Role::Administrator])
                .webauthn(relying_party)
                .build()
                .expect("MFA"),
        );
    }
    let fakes = Fakes::new();
    let router = browser_with(db, builder.build().expect("test config"), &fakes).await;
    (router, setup.expose().to_owned(), fakes.store)
}

async fn browser_with(db: DbPool, settings: AuthConfig, fakes: &Fakes) -> Router {
    let mut config = config();
    config.web_origin = Some(SITE.parse().expect("origin"));
    config
        .cors_allowed_origins
        .push(SITE.parse().expect("CORS rule"));
    // vault_body uses the real RSAuth client, so verify its proof with the matching adapter.
    let mut ports = fakes.ports();
    ports.vault.digest = Arc::new(ShaDigest);
    ports.tokens = Arc::new(RandomTokens);
    let auth = RsAuth::builder()
        .ports(ports)
        .config(settings)
        .build()
        .await
        .expect("provider");
    create_app(AppDependencies {
        stream_shutdown: Default::default(),
        config,
        db,
        auth,
        attachments: None,
    })
}

fn post(path: &str) -> Builder {
    request("POST", path).header(ORIGIN, SITE).header(CSRF, "1")
}

async fn empty(router: &Router, builder: Builder) -> Reply {
    send(router, builder.body(Body::empty()).expect("request")).await
}

/// The proof of a client that signs in at [`SITE`]. The fake protocol derives its session key
/// from the password.
fn server_proof(password: &str) -> String {
    let key = [b"session:", password.as_bytes()].concat();
    bind_to_server(SITE, &base64url::encode(&key)).expect("valid server URL")
}

fn password_start() -> Value {
    json!({
        "credentialRequest": base64url::encode(&FakeOpaque::request()),
        "registrationRequest": base64url::encode(&FakeOpaque::request()),
    })
}

fn password_finish(start: &Reply, current: &str, password: &str) -> Value {
    json!({
        "change": data(&start.body, "change"),
        "credentialFinalization": base64url::encode(&FakeOpaque::finalization(current)),
        "serverProof": server_proof(current),
        "registrationRecord": base64url::encode(&FakeOpaque::upload(password)),
    })
}

const DEVICE_START: &str = "/api/v1/account/password/start";
const DEVICE_FINISH: &str = "/api/v1/account/password/finish";

fn device_password(path: &str, token: &str, owner: &str) -> Builder {
    request("POST", path)
        .header(AUTHORIZATION, format!("Bearer {token}"))
        .header(OWNER, owner)
}

#[tokio::test]
async fn browser_password_requires_origin_session_and_one_matching_owner() {
    let (router, setup, _) = browser(false).await;
    let signup = register(&router, &setup).await;
    let (cookie, _) = session(&signup);
    let owner = signup.body["data"]["user"]["id"].as_str().expect("id");
    for path in [PASSWORD_START, PASSWORD_FINISH] {
        unauthorized(&empty(&router, post(path).header(OWNER, owner)).await);
        let response = empty(&router, request("POST", path).header(COOKIE, cookie)).await;
        assert_eq!(response.status, StatusCode::FORBIDDEN);
        for request in [
            post(path),
            post(path).header(OWNER, "another account"),
            post(path).header(OWNER, owner).header(OWNER, owner),
        ] {
            let response = empty(&router, request.header(COOKIE, cookie)).await;
            assert_eq!(response.status, StatusCode::PRECONDITION_FAILED);
            assert_eq!(response.body["code"], "ACCOUNT_CHANGED");
        }
    }
}

#[tokio::test]
async fn device_password_requires_a_bearer_and_the_selected_owner() {
    let (router, setup, _) = browser(false).await;
    let signup = register(&router, &setup).await;
    let (_, token) = session(&signup);
    for path in [DEVICE_START, DEVICE_FINISH] {
        unauthorized(&empty(&router, request("POST", path)).await);
        let reply = empty(&router, device_password(path, token, "another account")).await;
        assert_eq!(reply.status, StatusCode::PRECONDITION_FAILED);
        assert_eq!(reply.body["code"], "ACCOUNT_CHANGED");
    }
}

fn vault_body(owner: &str) -> Value {
    let (keys, slots) = crate::device::new_vault();
    let identity = Identity::generate(&mut OsRandom, owner).expect("key identity");
    json!(
        keys.create(&mut OsRandom, &identity, slots, None, 1)
            .expect("vault header")
    )
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn browser_and_native_password_changes_work_with_one_provider_connection(pool: DbPool) {
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .connect_with((*pool.connect_options()).clone())
        .await
        .expect("one-connection provider pool");
    let mut settings = config();
    settings.web_origin = Some(SITE.parse().expect("browser origin"));
    let (router, user, admin) = raw_sessions_with_config(pool, None, settings).await;
    for (device, account) in [(true, &user), (false, &admin)] {
        let token = data(account, "token");
        let cookie = format!("__Host-milestones={token}");
        let owner = account["data"]["user"]["id"].as_str().expect("id");
        let request = |paths| password_request(paths, device, &cookie, token, owner);
        let create = if device {
            super::request("POST", "/api/auth/vault")
                .header(AUTHORIZATION, format!("Bearer {token}"))
        } else {
            post("/web/api/auth/vault").header(COOKIE, &cookie)
        };
        let vault = vault_body(owner);
        let created = submit(&router, create, vault.clone()).await;
        assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);

        let new = "another disposable password";
        let (login, proof) = Login::start(PASSWORD).expect("password proof");
        let (registration, upload) = Registration::start(new, rsauth::Password::DEFAULT_MIN_CHARS)
            .expect("password registration");
        let start = submit(
            &router, request([PASSWORD_START, DEVICE_START]),
            json!({"credentialRequest": base64url::encode(&proof), "registrationRequest": base64url::encode(&upload)}),
        ).await;
        assert_eq!(start.status, StatusCode::OK, "{}", start.body);
        let credentials =
            |key| base64url::decode(data(&start.body, key)).expect("credential bytes");
        let proof = login
            .finish(PASSWORD, &credentials("credentialResponse"))
            .expect("current password");
        let registered = registration
            .finish(new, &credentials("registrationResponse"))
            .expect("new password");
        let changed = submit(
            &router,
            request([PASSWORD_FINISH, DEVICE_FINISH]),
            json!({
                "change": data(&start.body, "change"),
                "credentialFinalization": base64url::encode(&proof.finalization),
                "serverProof": bind_to_server(SITE, &base64url::encode(&proof.session_key)).expect("valid server URL"),
                "registrationRecord": base64url::encode(&registered.upload),
            }),
        )
        .await;
        assert_eq!(changed.status, StatusCode::OK, "{}", changed.body);
        let current = read(&router, "/api/auth/vault", Some(token)).await;
        assert_eq!(current.status, StatusCode::OK, "{}", current.body);
        assert_eq!(current.body["data"]["kid"], vault["kid"]);
        assert_eq!(current.body["data"]["epoch"], 1);
    }
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn browser_password_defers_to_rsauth_mfa(pool: DbPool) {
    migrate::prepare(&pool, true).await.expect("migrate");
    let (router, setup, _) = browser_on(pool, true).await;
    let signup = register(&router, &setup).await;
    let (cookie, token) = session(&signup);
    let owner = signup.body["data"]["user"]["id"].as_str().expect("id");
    let denied = submit(
        &router,
        post(PASSWORD_START)
            .header(COOKIE, cookie)
            .header(OWNER, owner),
        password_start(),
    )
    .await;
    assert_eq!(denied.status, StatusCode::UNAUTHORIZED);
    assert_eq!(denied.body["code"], "MFA_ENROLLMENT_REQUIRED");
    let native = submit(
        &router,
        device_password(DEVICE_START, token, owner),
        password_start(),
    )
    .await;
    assert_eq!(native.status, StatusCode::UNAUTHORIZED);
    assert_eq!(native.body["code"], "MFA_ENROLLMENT_REQUIRED");
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn browser_password_and_vault_creation_share_the_account_lock(pool: DbPool) {
    password_and_vault_creation_share_the_account_lock(pool, false).await;
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn device_password_and_vault_creation_share_the_account_lock(pool: DbPool) {
    password_and_vault_creation_share_the_account_lock(pool, true).await;
}

fn password_request(
    [browser, native]: [&str; 2],
    device: bool,
    cookie: &str,
    token: &str,
    owner: &str,
) -> Builder {
    if device {
        device_password(native, token, owner)
    } else {
        post(browser).header(COOKIE, cookie).header(OWNER, owner)
    }
}

async fn password_and_vault_creation_share_the_account_lock(pool: DbPool, device: bool) {
    migrate::prepare(&pool, true).await.expect("migrate");
    let fakes = Fakes::new();
    let setup = RandomTokens.issue().0;
    let settings = AuthConfig::builder()
        .encryption(
            rsauth::EncryptionConfig::new(rsauth::testing::Fakes::ENCRYPTION_KEY)
                .expect("test encryption key"),
        )
        .public_url(SITE)
        .setup_token(setup.expose())
        .opaque_setup(Fakes::SETUP)
        .build()
        .expect("test config");
    let router = browser_with(pool.clone(), settings, &fakes).await;
    let signup = register(&router, setup.expose()).await;
    let (cookie, token) = session(&signup);
    let owner = signup.body["data"]["user"]["id"].as_str().expect("id");
    let password = |paths| password_request(paths, device, cookie, token, owner);
    let start = submit(
        &router,
        password([PASSWORD_START, DEVICE_START]),
        password_start(),
    )
    .await;
    assert_eq!(start.status, StatusCode::OK, "{}", start.body);
    let other = login(&router, PASSWORD).await;
    let (other_cookie, _) = session(&other);
    let new = "another disposable password";
    let proof = password_finish(&start, PASSWORD, new);
    let native =
        || request("POST", "/api/auth/vault").header(AUTHORIZATION, format!("Bearer {token}"));
    let web = || post("/web/api/auth/vault").header(COOKIE, cookie);
    assert_account_change_contention(
        &router,
        &pool,
        owner,
        password([PASSWORD_FINISH, DEVICE_FINISH]),
        native,
        web(),
        &proof,
    )
    .await;
    let reply = submit(&router, password([PASSWORD_FINISH, DEVICE_FINISH]), proof).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert!(!reply.headers.contains_key(SET_COOKIE));
    assert_eq!(
        empty(&router, request("GET", PROFILE).header(COOKIE, cookie))
            .await
            .status,
        StatusCode::OK
    );
    unauthorized(
        &empty(
            &router,
            request("GET", PROFILE).header(COOKIE, other_cookie),
        )
        .await,
    );
    assert_eq!(
        login(&router, PASSWORD).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(login(&router, new).await.status, StatusCode::OK);

    assert_password_refresh_preserves_the_vault(
        &router,
        password([PASSWORD_START, DEVICE_START]),
        password([PASSWORD_FINISH, DEVICE_FINISH]),
        native(),
        owner,
        token,
        new,
    )
    .await;
}

async fn assert_password_refresh_preserves_the_vault(
    router: &Router,
    start: Builder,
    finish: Builder,
    create: Builder,
    owner: &str,
    token: &str,
    current: &str,
) {
    let vault = vault_body(owner);
    let next = submit(router, start, password_start()).await;
    assert_eq!(next.status, StatusCode::OK);
    let created = submit(router, create, vault.clone()).await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    let rotated = submit(router, finish, password_finish(&next, current, PASSWORD)).await;
    assert_eq!(rotated.status, StatusCode::OK, "{}", rotated.body);
    assert_eq!(login(router, PASSWORD).await.status, StatusCode::OK);
    let fetched = read(router, "/api/auth/vault", Some(token)).await;
    assert_eq!(fetched.status, StatusCode::OK, "{}", fetched.body);
    assert_eq!(fetched.body["data"]["kid"], vault["kid"]);
    assert_eq!(fetched.body["data"]["epoch"], 1);
}

async fn assert_account_change_contention(
    router: &Router,
    pool: &DbPool,
    owner: &str,
    password: Builder,
    native: impl Fn() -> Builder,
    web: Builder,
    proof: &Value,
) {
    let keys = KeyWrites::new(pool);
    let guard = keys
        .lock([owner.parse().expect("account UUID")], true)
        .await
        .expect("first change owns the key lock");
    let (polling, reading) = oneshot::channel();
    let body = Body::from_stream(futures_util::stream::once(async move {
        let _ = polling.send(());
        Ok::<_, io::Error>(Bytes::from_static(b"{}"))
    }));
    let slow = native()
        .header(CONTENT_TYPE, "application/json")
        .body(body)
        .expect("vault request");
    for response in [
        submit(router, password, proof.clone()).await,
        submit(router, native(), json!({})).await,
        submit(router, web, json!({})).await,
        send(router, slow).await,
    ] {
        assert_eq!(
            response.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{}",
            response.body
        );
        assert_eq!(response.body["code"], "ENCRYPTION_BUSY");
    }
    assert!(
        reading.await.is_err(),
        "busy vault write parsed an untrusted body"
    );
    guard.release().await.expect("release the account key lock");
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn separate_accounts_create_vaults_after_provider_connections_are_released(pool: DbPool) {
    let pool = PgPoolOptions::new()
        .max_connections(2)
        .connect_with((*pool.connect_options()).clone())
        .await
        .expect("two-connection app pool");
    let mut settings = config();
    settings.web_origin = Some(SITE.parse().expect("browser origin"));
    let (router, user, admin) = raw_sessions_with_config(pool.clone(), None, settings).await;

    let pause_body = |builder: Builder, owner: &str| {
        let (reading, arrived) = oneshot::channel();
        let (resume, paused) = oneshot::channel();
        let vault = serde_json::to_vec(&vault_body(owner)).expect("JSON vault");
        let body = Body::from_stream(futures_util::stream::once(async move {
            reading.send(()).expect("body is being read");
            paused.await.expect("release the body");
            Ok::<_, io::Error>(Bytes::from(vault))
        }));
        let request = builder
            .header(CONTENT_TYPE, "application/json")
            .body(body)
            .expect("vault request");
        (request, arrived, resume)
    };
    let (native, native_reading, resume_native) = pause_body(
        request("POST", "/api/auth/vault")
            .header(AUTHORIZATION, format!("Bearer {}", data(&user, "token"))),
        user["data"]["user"]["id"].as_str().expect("owner"),
    );
    let (web, web_reading, resume_web) = pause_body(
        post("/web/api/auth/vault").header(
            COOKIE,
            format!("__Host-milestones={}", data(&admin, "token")),
        ),
        admin["data"]["user"]["id"].as_str().expect("owner"),
    );
    let mut native = std::pin::pin!(send(&router, native));
    let mut web = std::pin::pin!(send(&router, web));
    tokio::select! {
        _ = async {
            native_reading.await.expect("native body is being read");
            web_reading.await.expect("browser body is being read");
        } => {}
        reply = &mut native => panic!("native vault rejected before staging: {}", reply.body),
        reply = &mut web => panic!("browser vault rejected before staging: {}", reply.body),
    }

    // The requests have authenticated. Hold the provider connections while both bodies finish.
    let connections = (
        pool.acquire().await.expect("first connection"),
        pool.acquire().await.expect("second connection"),
    );
    resume_native.send(()).expect("resume native body");
    assert!(native.as_mut().now_or_never().is_none());
    resume_web.send(()).expect("resume browser body");
    assert!(
        web.as_mut().now_or_never().is_none(),
        "the second account waits for a provider connection"
    );
    drop(connections);

    let (native, web) = tokio::join!(native, web);
    assert_eq!(native.status, StatusCode::CREATED, "{}", native.body);
    assert_eq!(web.status, StatusCode::CREATED, "{}", web.body);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn encrypted_backup_requests_bind_the_owner_and_hosted_archives_are_absent(pool: DbPool) {
    let mut settings = config();
    settings.web_origin = Some(SITE.parse().expect("browser origin"));
    let (router, user, admin) = raw_sessions_with_config(pool, None, settings).await;
    let device = crate::sealed::Device::new(&router, &user).await;
    let owner = device.account.as_str();
    let other = admin["data"]["user"]["id"].as_str().expect("other account");
    let token = data(&user, "token");
    let cookie = format!("__Host-milestones={token}");

    for (method, path, input) in [
        (
            "POST",
            "/api/v1/sealed/backup-collisions",
            Some(json!({"ids":[uuid::Uuid::now_v7()]})),
        ),
        ("GET", "/api/v1/sealed/backup-position", None),
    ] {
        let web = format!("/web{path}");
        let browser = || request(method, &web).header(ORIGIN, SITE).header(CSRF, "1");
        unauthorized(&empty(&router, browser()).await);
        let signed_in = || browser().header(COOKIE, &cookie);
        for invalid in [
            signed_in().header(OWNER, other),
            signed_in().header(OWNER, owner).header(OWNER, owner),
            signed_in().header(OWNER, owner).header(OWNER, other),
        ] {
            let denied = empty(&router, invalid).await;
            assert_eq!(
                denied.status,
                StatusCode::PRECONDITION_FAILED,
                "{}",
                denied.body
            );
            assert_eq!(denied.body["code"], "ACCOUNT_CHANGED");
            assert_eq!(denied.headers[CACHE_CONTROL], "private, no-store");
        }

        for valid in [
            signed_in().header(OWNER, owner),
            request(method, path).header(AUTHORIZATION, format!("Bearer {token}")),
        ] {
            let reply = match &input {
                Some(body) => submit(&router, valid, body.clone()).await,
                None => empty(&router, valid).await,
            };
            assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
        }
    }

    for (method, suffix) in [
        ("POST", ""),
        ("POST", "/preview"),
        ("POST", "/merge"),
        ("POST", "/preview/encrypted"),
        ("POST", "/merge/encrypted"),
        ("GET", "/{id}"),
        ("GET", "/{id}/download"),
        ("POST", "/{id}/download"),
    ] {
        let path = format!("/api/v1/backups{}", suffix.replace("{id}", other));
        let web = format!("/web{path}");
        let browser = request(method, &web).header(ORIGIN, SITE).header(CSRF, "1");
        for client in [
            browser.header(COOKIE, &cookie).header(OWNER, owner),
            request(method, &path).header(AUTHORIZATION, format!("Bearer {token}")),
        ] {
            let reply = empty(&router, client).await;
            assert_eq!(
                reply.status,
                StatusCode::NOT_FOUND,
                "{path}: {}",
                reply.body
            );
        }
    }
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn denied_sync_requests_do_not_identify_an_owner(pool: DbPool) {
    let mut settings = config();
    settings.web_origin = Some(SITE.parse().expect("browser origin"));
    let (router, user, _) = raw_sessions_with_config(pool, None, settings).await;
    let token = data(&user, "token");
    let cookie = format!("__Host-milestones={token}");
    let web = format!("/web{SPACES}");
    let owner = user["data"]["user"]["id"].as_str().expect("owner");
    for url in [SPACES, web.as_str()] {
        let anonymous = read(&router, url, None).await;
        unauthorized(&anonymous);
        assert!(!anonymous.headers.contains_key(OWNER));
        assert!(!anonymous.body.to_string().contains(owner));
        assert_eq!(anonymous.headers[CACHE_CONTROL], "private, no-store");
    }
    for missing_vault in [
        read(&router, SPACES, Some(token)).await,
        empty(&router, request("GET", &web).header(COOKIE, &cookie)).await,
    ] {
        assert_eq!(
            missing_vault.status,
            StatusCode::CONFLICT,
            "{}",
            missing_vault.body
        );
        assert_eq!(missing_vault.body["code"], "VAULT_MISSING");
        assert!(!missing_vault.headers.contains_key(OWNER));
        assert!(!missing_vault.body.to_string().contains(owner));
        assert_eq!(missing_vault.headers[CACHE_CONTROL], "private, no-store");
    }
    let denied = empty(
        &router,
        request("GET", &web)
            .header(COOKIE, &cookie)
            .header(ORIGIN, "https://other.example.org"),
    )
    .await;
    assert_eq!(denied.status, StatusCode::FORBIDDEN);
    assert!(!denied.headers.contains_key(OWNER));
    assert!(!denied.body.to_string().contains(owner));
    assert_eq!(denied.headers[CACHE_CONTROL], "private, no-store");
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn browser_and_native_sync_identify_only_the_authenticated_account(pool: DbPool) {
    let mut settings = config();
    settings.web_origin = Some(SITE.parse().expect("origin"));
    let (router, user, admin) = raw_sessions_with_config(pool, None, settings).await;
    assert_ne!(user["data"]["user"]["id"], admin["data"]["user"]["id"]);
    for (account, other) in [(&user, &admin), (&admin, &user)] {
        let device = crate::sealed::Device::new(&router, account).await;
        let token = data(account, "token");
        let cookie = format!("__Host-milestones={token}");
        let other_id = other["data"]["user"]["id"].as_str().expect("other account");
        let browser = || request("GET", &format!("/web{SPACES}")).header(COOKIE, &cookie);
        let wrong_account = empty(&router, browser().header(OWNER, other_id)).await;
        assert_eq!(wrong_account.status, StatusCode::PRECONDITION_FAILED);
        assert_eq!(wrong_account.body["code"], "ACCOUNT_CHANGED");
        for page in [
            read(&router, SPACES, Some(token)).await,
            empty(&router, browser()).await,
        ] {
            assert_eq!(page.status, StatusCode::OK, "{}", page.body);
            assert_eq!(page.headers[CACHE_CONTROL], "private, no-store");
            let spaces = page.body["data"]["spaces"].as_array().expect("spaces");
            assert_eq!(spaces.len(), 1);
            assert_eq!(spaces[0]["id"], device.account);
        }
    }
}

#[tokio::test]
async fn native_and_browser_setup_share_the_provider_rate_limit() {
    const NATIVE: &str = "/api/auth/setup";
    const BROWSER: &str = "/web/api/auth/setup";

    let fakes = Fakes::new();
    fakes
        .clock
        .set("2026-03-01T12:00:00Z".parse().expect("start time"));
    let config = AuthConfig::builder()
        .encryption(
            rsauth::EncryptionConfig::new(rsauth::testing::Fakes::ENCRYPTION_KEY)
                .expect("test encryption key"),
        )
        .public_url(SITE)
        .setup_token("test-only-setup-token")
        .opaque_setup(Fakes::SETUP)
        .trusted_proxies(vec!["10.0.0.1".parse().expect("trusted proxy address")])
        .rate_limit_per_minute(2)
        .build()
        .expect("provider configuration");
    let router = browser_with(unreachable(), config, &fakes).await;
    let setup = |path: &str, peer: [u8; 4], forwarded: &str| {
        request("GET", path)
            .extension(ConnectInfo(SocketAddr::from((peer, 3000))))
            .header("x-forwarded-for", forwarded)
    };
    let direct = [192, 0, 2, 1];
    let proxy = [10, 0, 0, 1];

    assert_eq!(
        empty(&router, setup(NATIVE, direct, "198.51.100.1"))
            .await
            .status,
        StatusCode::OK
    );
    assert_eq!(
        empty(&router, setup(BROWSER, proxy, "203.0.113.1, 192.0.2.1"))
            .await
            .status,
        StatusCode::OK
    );
    let limited = empty(&router, setup(BROWSER, direct, "198.51.100.2")).await;
    assert_eq!(limited.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(limited.headers[RETRY_AFTER], "30");
    assert_eq!(limited.body["code"], "RATE_LIMITED");
    assert_eq!(limited.body["details"]["retryAfterSecs"], 30);
    assert_eq!(
        empty(&router, setup(NATIVE, proxy, "192.0.2.2"))
            .await
            .status,
        StatusCode::OK
    );

    fakes
        .clock
        .set("2026-03-01T12:00:30Z".parse().expect("refill time"));
    assert_eq!(
        empty(&router, setup(NATIVE, direct, "198.51.100.3"))
            .await
            .status,
        StatusCode::OK
    );
    assert_eq!(
        empty(&router, setup(BROWSER, proxy, "192.0.2.1"))
            .await
            .status,
        StatusCode::TOO_MANY_REQUESTS
    );
}

async fn submit(router: &Router, builder: Builder, body: Value) -> Reply {
    send(
        router,
        builder
            .header(CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .expect("request"),
    )
    .await
}

async fn register(router: &Router, setup: &str) -> Reply {
    let start = submit(
        router,
        post("/web/api/auth/opaque/register/start"),
        json!({
            "username": "root", "registrationRequest": base64url::encode(&FakeOpaque::request())
        }),
    )
    .await;
    assert_eq!(start.status, StatusCode::OK);
    submit(
        router,
        post("/web/api/auth/opaque/register/finish"),
        json!({
            "registration": data(&start.body, "registration"),
            "displayName": "Root", "setupToken": setup,
            "registrationRecord": base64url::encode(&FakeOpaque::upload(PASSWORD))
        }),
    )
    .await
}

async fn login(router: &Router, password: &str) -> Reply {
    opaque(router, password, post(LOGIN), post(LOGIN_FINISH)).await
}

async fn opaque(router: &Router, password: &str, start: Builder, finish: Builder) -> Reply {
    let start = submit(
        router,
        start,
        json!({
            "username": "root", "credentialRequest": base64url::encode(&FakeOpaque::request())
        }),
    )
    .await;
    assert_eq!(start.status, StatusCode::OK);
    assert!(!data(&start.body, "credentialResponse").is_empty());
    assert!(!start.headers.contains_key(SET_COOKIE));
    submit(
        router,
        finish,
        json!({
            "login": data(&start.body, "login"),
            "credentialFinalization": base64url::encode(&FakeOpaque::finalization(password)),
            "serverProof": server_proof(password),
        }),
    )
    .await
}

fn session(reply: &Reply) -> (&str, &str) {
    assert_eq!(reply.headers[CACHE_CONTROL], "private, no-store");
    assert_eq!(reply.headers.get_all(SET_COOKIE).iter().count(), 1);
    let header = &reply.headers[SET_COOKIE];
    assert!(header.is_sensitive());
    let (pair, flags) = header
        .to_str()
        .expect("cookie")
        .split_once("; ")
        .expect("attributes");
    // The desktop app forgets a cookie without an age when it closes.
    assert_eq!(
        flags,
        "Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=7776000"
    );
    let token = pair
        .strip_prefix("__Host-milestones=")
        .expect("host-only cookie");
    assert!(!token.is_empty());
    assert!(!reply.body.to_string().contains(token));
    assert!(reply.body["data"].get("token").is_none());
    assert!(reply.body["data"]["expiresAt"].is_string());
    assert!(reply.body["data"]["user"]["id"].is_string());
    (pair, token)
}

#[derive(Default)]
struct Logs(Mutex<Vec<u8>>);

impl Write for &Logs {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().expect("logs").write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn provider_issues_and_revokes_browser_sessions(pool: DbPool) {
    const LOGIN_REQUEST_ID: &str = "browser-session-log-test-login";
    let logs = Arc::new(Logs::default());
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(Arc::clone(&logs))
        .finish();
    // A global subscriber keeps shared tracing callsites enabled across parallel auth tests.
    tracing::subscriber::set_global_default(subscriber).expect("auth integration log subscriber");
    let (router, setup, store) = migrated(pool).await;
    let registration = register(&router, &setup).await;
    assert_eq!(registration.status, StatusCode::CREATED);
    let (first, first_token) = session(&registration);

    let failed = login(&router, "incorrect").await;
    assert_eq!(failed.status, StatusCode::UNAUTHORIZED);
    assert_eq!(failed.body["code"], "INVALID_CREDENTIALS");
    assert!(!failed.headers.contains_key(SET_COOKIE));

    let signed = opaque(
        &router,
        PASSWORD,
        post(LOGIN),
        post(LOGIN_FINISH).header(REQUEST_ID_HEADER, LOGIN_REQUEST_ID),
    )
    .await;
    assert_eq!(signed.status, StatusCode::OK);
    let (cookie, token) = session(&signed);
    assert!(first != cookie);
    let sessions = store.all_sessions();
    assert_eq!(sessions.len(), 2);
    for raw in [first_token, token] {
        assert!(
            sessions
                .iter()
                .any(|entry| entry.token_hash == RandomTokens.hash(raw))
        );
    }
    let profile = empty(
        &router,
        request("GET", PROFILE).header(COOKIE, format!("theme=dark; {cookie}")),
    )
    .await;
    assert_eq!(profile.status, StatusCode::OK);
    assert_eq!(
        profile.body["data"]["id"],
        signed.body["data"]["user"]["id"]
    );
    assert!(!profile.body.to_string().contains(token));
    let subscribe = || request("GET", "/web/api/v1/changes/stream").header(COOKIE, cookie);
    drop(stream::open(&router, subscribe()).await);
    let changes = || request("GET", "/web/api/v1/changes?ownerId=other").header(COOKIE, cookie);
    let rejected = empty(&router, changes()).await;
    assert_eq!(rejected.status, StatusCode::BAD_REQUEST);
    assert_eq!(rejected.headers[CACHE_CONTROL], "private, no-store");

    unauthorized(&empty(&router, request("GET", ME).header(COOKIE, cookie)).await);
    assert_eq!(read(&router, ME, Some(token)).await.status, StatusCode::OK);
    crate::providers::disabled(&router, token).await;
    let logout = empty(&router, post(LOGOUT).header(COOKIE, cookie)).await;
    assert_eq!(logout.status, StatusCode::NO_CONTENT);
    assert_eq!(
        logout.headers[SET_COOKIE],
        "__Host-milestones=; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=0"
    );
    assert_eq!(store.all_sessions().len(), 1);
    unauthorized(&read(&router, ME, Some(token)).await);
    unauthorized(&empty(&router, changes()).await);
    unauthorized(&empty(&router, subscribe()).await);
    unauthorized(
        &empty(
            &router,
            request("GET", MALFORMED_CHANGES).header(COOKIE, cookie),
        )
        .await,
    );
    let expired = empty(&router, post(LOGOUT).header(COOKIE, cookie)).await;
    unauthorized(&expired);
    assert_eq!(expired.headers[SET_COOKIE], logout.headers[SET_COOKIE]);
    assert_eq!(
        empty(&router, request("GET", PROFILE).header(COOKIE, first))
            .await
            .status,
        StatusCode::OK
    );

    let bytes = logs.0.lock().expect("logs");
    let output = std::str::from_utf8(&bytes).expect("UTF-8 logs");
    assert!(
        output
            .lines()
            .any(|line| line.contains(LOGIN_FINISH) && line.contains(LOGIN_REQUEST_ID)),
        "missing request log for the successful browser login"
    );
    assert!(output.contains("/api/v1/ai/provider"));
    for secret in [
        token,
        first_token,
        &setup,
        PASSWORD,
        crate::providers::SECRET,
    ] {
        assert!(!output.contains(secret));
    }
}

#[tokio::test]
async fn preserves_mfa_challenges_without_a_cookie() {
    let (router, setup, _) = browser(true).await;
    assert_eq!(register(&router, &setup).await.status, StatusCode::CREATED);
    let reply = login(&router, PASSWORD).await;
    assert_eq!(reply.status, StatusCode::ACCEPTED);
    assert_eq!(reply.body["data"]["status"], "mfa_enrollment_required");
    assert!(!reply.headers.contains_key(SET_COOKIE));
    let challenge = data(&reply.body, "challenge");
    let begin = submit(
        &router,
        post("/web/api/auth/mfa/totp/begin"),
        json!({"challenge":challenge}),
    )
    .await;
    assert_eq!(begin.status, StatusCode::OK);
    assert!(!data(&begin.body, "secret").is_empty());
    assert!(!begin.headers.contains_key(SET_COOKIE));
}

#[tokio::test]
async fn password_reauthentication_retires_only_the_replaced_browser_session() {
    let (router, setup, _) = browser(false).await;
    let first = register(&router, &setup).await;
    let (cookie, token) = session(&first);
    let other = login(&router, PASSWORD).await;
    let (_, other_token) = session(&other);
    let replaced = opaque(
        &router,
        PASSWORD,
        post(LOGIN).header(COOKIE, cookie),
        post(LOGIN_FINISH).header(COOKIE, cookie),
    )
    .await;
    let (current_cookie, current_token) = session(&replaced);
    unauthorized(&read(&router, ME, Some(token)).await);
    assert_eq!(
        read(&router, ME, Some(other_token)).await.status,
        StatusCode::OK
    );
    assert_eq!(
        read(&router, ME, Some(current_token)).await.status,
        StatusCode::OK
    );
    let owner = replaced.body["data"]["user"]["id"].as_str().unwrap();
    let stale = empty(
        &router,
        post("/web/api/auth/sessions/revoke-others")
            .header(COOKIE, current_cookie)
            .header(OWNER, "018d0000-0000-7000-8000-000000000001"),
    )
    .await;
    assert_eq!(stale.status, StatusCode::PRECONDITION_FAILED);
    assert_eq!(stale.body["code"], "ACCOUNT_CHANGED");
    let sessions = empty(
        &router,
        request("GET", "/web/api/auth/sessions")
            .header(COOKIE, current_cookie)
            .header(OWNER, owner),
    )
    .await;
    assert_eq!(sessions.status, StatusCode::OK, "{}", sessions.body);
    assert_eq!(sessions.body["total"], 2);
    let id = sessions.body["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|listed| listed["current"] == false)
        .unwrap()["id"]
        .as_str()
        .unwrap();
    let removed = empty(
        &router,
        request("DELETE", &format!("/web/api/auth/sessions/{id}"))
            .header(COOKIE, current_cookie)
            .header(OWNER, owner)
            .header(ORIGIN, SITE)
            .header(CSRF, "1"),
    )
    .await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT, "{}", removed.body);
    unauthorized(&read(&router, ME, Some(other_token)).await);
    assert_eq!(
        read(&router, ME, Some(current_token)).await.status,
        StatusCode::OK
    );
    let further = login(&router, PASSWORD).await;
    let (_, further_token) = session(&further);
    let bulk = empty(
        &router,
        post("/web/api/auth/sessions/revoke-others")
            .header(COOKIE, current_cookie)
            .header(OWNER, owner),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::NO_CONTENT, "{}", bulk.body);
    unauthorized(&read(&router, ME, Some(further_token)).await);
    assert_eq!(
        read(&router, ME, Some(current_token)).await.status,
        StatusCode::OK
    );
}

async fn key_options(router: &Router, builder: Builder, body: Value) -> Vec<u8> {
    let reply = submit(router, builder, body).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert!(!reply.headers.contains_key(SET_COOKIE));
    let challenge = bind_to_server(SITE, data(&reply.body, "challenge")).expect("valid server URL");
    base64url::decode(&challenge).expect("WebAuthn challenge")
}

async fn register_key(router: &Router, cookie: &str, id: &[u8], mut body: Value) -> Reply {
    let options = key_options(
        router,
        post("/web/api/auth/mfa/webauthn/register/begin").header(COOKIE, cookie),
        body.clone(),
    )
    .await;
    let key = FakeKeys::attestation(id, b"test public key", &options);
    let credential = base64url::encode(&key.credential_id);
    body["credential"] = json!({
        "id": credential, "rawId": credential, "type": "public-key",
        "response": {
            "clientDataJSON": base64url::encode(&key.client_data),
            "attestationObject": base64url::encode(&key.attestation_object),
            "transports": key.transports,
        },
    });
    submit(
        router,
        post("/web/api/auth/mfa/webauthn/register/finish").header(COOKIE, cookie),
        body,
    )
    .await
}

async fn verify_key(
    router: &Router,
    challenge: &str,
    count: u32,
    begin: Builder,
    finish: Builder,
) -> Reply {
    let options = key_options(router, begin, json!({"challenge":challenge})).await;
    let key = FakeKeys::assertion(b"desk", b"test public key", &options, count);
    let credential = base64url::encode(&key.credential_id);
    submit(
        router,
        finish,
        json!({
            "challenge": challenge,
            "credential": {
                "id": credential, "rawId": credential, "type": "public-key",
                "response": {
                    "clientDataJSON": base64url::encode(&key.client_data),
                    "authenticatorData": base64url::encode(&key.authenticator_data),
                    "signature": base64url::encode(&key.signature),
                },
            },
        }),
    )
    .await
}

#[tokio::test]
async fn replaces_cookies_only_when_mfa_issues_a_session() {
    let (router, setup, _) = browser(true).await;
    let registered = register(&router, &setup).await;
    let (initial, _) = session(&registered);
    let first = login(&router, PASSWORD).await;
    assert_eq!(first.status, StatusCode::ACCEPTED);
    assert_eq!(first.body["data"]["status"], "mfa_enrollment_required");
    let enrolled = register_key(
        &router,
        initial,
        b"desk",
        json!({"challenge": data(&first.body, "challenge")}),
    )
    .await;
    assert_eq!(enrolled.status, StatusCode::OK);
    let (current, _) = session(&enrolled);
    assert!(current != initial);
    unauthorized(&empty(&router, request("GET", PROFILE).header(COOKIE, initial)).await);

    let second = login(&router, PASSWORD).await;
    assert_eq!(second.status, StatusCode::ACCEPTED);
    assert_eq!(second.body["data"]["status"], "mfa_required");
    assert!(!second.headers.contains_key(SET_COOKIE));
    let challenge = data(&second.body, "challenge");
    let verified = verify_key(
        &router,
        challenge,
        1,
        post("/web/api/auth/mfa/webauthn/begin").header(COOKIE, current),
        post("/web/api/auth/mfa/webauthn/finish").header(COOKIE, current),
    )
    .await;
    assert_eq!(verified.status, StatusCode::OK);
    let (replacement, _) = session(&verified);
    assert!(replacement != current);

    let added = register_key(&router, replacement, b"backup", json!({})).await;
    assert_eq!(added.status, StatusCode::CREATED);
    assert_eq!(
        added.body["data"]["credentialId"],
        base64url::encode(b"backup")
    );
    assert!(!added.headers.contains_key(SET_COOKIE));
    let profile = empty(&router, request("GET", PROFILE).header(COOKIE, replacement)).await;
    assert_eq!(profile.status, StatusCode::OK);
    assert_eq!(
        profile.body["data"]["id"],
        registered.body["data"]["user"]["id"]
    );

    let native = opaque(
        &router,
        PASSWORD,
        request("POST", "/api/auth/opaque/login/start"),
        request("POST", "/api/auth/opaque/login/finish"),
    )
    .await;
    assert_eq!(native.status, StatusCode::ACCEPTED);
    let signed = verify_key(
        &router,
        data(&native.body, "challenge"),
        2,
        request("POST", "/api/auth/mfa/webauthn/begin"),
        request("POST", "/api/auth/mfa/webauthn/finish"),
    )
    .await;
    assert_eq!(signed.status, StatusCode::OK);
    assert!(!signed.headers.contains_key(SET_COOKIE));
    assert_eq!(
        read(&router, ME, Some(data(&signed.body, "token")))
            .await
            .status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn unknown_browser_routes_stay_private() {
    let (router, setup, store) = browser(false).await;
    let registered = register(&router, &setup).await;
    let (cookie, _) = session(&registered);
    for builder in [
        request("GET", "/web/api/auth/me/"),
        request("GET", "/web/api/auth/sessions/unknown/extra"),
        request("GET", "/web/api/v1/unknown"),
        post("/web/api/auth/unknown"),
        post("/web/api/auth/oidc/session"),
        post("/web/api/auth/oidc/setup"),
        post("/web/api/auth/opaque/login/finish/"),
        post("/web/api/auth/logout/"),
    ] {
        let response = empty(&router, builder.header(COOKIE, cookie)).await;
        assert_eq!(response.status, StatusCode::NOT_FOUND);
        assert_eq!(response.body["code"], "NOT_FOUND");
        assert_eq!(response.headers[CACHE_CONTROL], "private, no-store");
        assert!(!response.headers.contains_key(ACCESS_CONTROL_ALLOW_ORIGIN));
        assert!(!response.headers.contains_key(SET_COOKIE));
    }
    assert_eq!(store.all_sessions().len(), 1);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn browser_admin_can_approve_disable_and_reenable_other_accounts(pool: DbPool) {
    migrate::prepare(&pool, true).await.expect("migrate");
    let setup = RandomTokens.issue().0;
    let settings = AuthConfig::builder()
        .encryption(EncryptionConfig::new(Fakes::ENCRYPTION_KEY).expect("fixture key"))
        .public_url(SITE)
        .setup_token(setup.expose())
        .opaque_setup(generate_setup())
        .registration(Signups::Pending)
        .build()
        .expect("provider configuration");
    let auth = RsAuth::builder()
        .pool(pool.clone())
        .config(settings)
        .build()
        .await
        .expect("provider");
    let mut settings = config();
    settings.web_origin = Some(SITE.parse().expect("browser origin"));
    let router = crate::app_with_storage(pool, &auth, None, settings);
    let admin = crate::register(&router, "root", Some(setup.expose())).await;
    let member = crate::register(&router, "gardener", None).await;
    let fields = |session: &Value| {
        (
            format!("__Host-milestones={}", data(session, "token")),
            session["data"]["user"]["id"]
                .as_str()
                .expect("id")
                .to_owned(),
        )
    };
    let (admin, owner) = fields(&admin);
    let (member, target) = fields(&member);
    let path = format!("{ACCOUNTS}/{target}");
    let approval = format!("{path}/approve");
    let access = |builder: Builder| builder.header(COOKIE, &admin).header(OWNER, &owner);
    let patch = || {
        request("PATCH", &path)
            .header(ORIGIN, SITE)
            .header(CSRF, "1")
    };

    unauthorized(&empty(&router, request("GET", ACCOUNTS).header(OWNER, &owner)).await);
    let list = empty(
        &router,
        access(request("GET", &format!("{ACCOUNTS}?limit=1"))),
    )
    .await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.body);
    assert_eq!(list.body["total"], 2);
    assert_eq!(list.body["items"][0]["id"], target);
    assert_eq!(list.body["items"][0]["pending"], true);
    assert_eq!(list.headers[CACHE_CONTROL], "private, no-store");

    let wrong = empty(
        &router,
        post(&approval)
            .header(COOKIE, &admin)
            .header(OWNER, &target),
    )
    .await;
    assert_eq!(wrong.status, StatusCode::PRECONDITION_FAILED);
    assert_eq!(wrong.body["code"], "ACCOUNT_CHANGED");
    let foreign = empty(
        &router,
        access(
            request("POST", &approval)
                .header(ORIGIN, "https://other.example")
                .header(CSRF, "1"),
        ),
    )
    .await;
    assert_eq!(foreign.status, StatusCode::FORBIDDEN);
    let missing_csrf = empty(
        &router,
        access(request("POST", &approval).header(ORIGIN, SITE)),
    )
    .await;
    assert_eq!(missing_csrf.status, StatusCode::FORBIDDEN);

    let approved = empty(&router, access(post(&approval))).await;
    assert_eq!(approved.status, StatusCode::OK, "{}", approved.body);
    assert_eq!(approved.body["data"]["pending"], false);
    assert!(!approved.headers.contains_key(SET_COOKIE));
    let user = |builder: Builder| builder.header(COOKIE, &member).header(OWNER, &target);
    let denied = empty(&router, user(request("GET", ACCOUNTS))).await;
    assert_eq!(denied.status, StatusCode::FORBIDDEN);
    let denied = submit(
        &router,
        user(
            request("PATCH", &format!("{ACCOUNTS}/{owner}"))
                .header(ORIGIN, SITE)
                .header(CSRF, "1"),
        ),
        json!({"disabled":true}),
    )
    .await;
    assert_eq!(denied.status, StatusCode::FORBIDDEN);
    let narrowed = submit(
        &router,
        access(patch()),
        json!({"disabled":false,"role":"administrator"}),
    )
    .await;
    assert_eq!(narrowed.status, StatusCode::BAD_REQUEST);
    let self_update = submit(
        &router,
        access(
            request("PATCH", &format!("{ACCOUNTS}/{owner}"))
                .header(ORIGIN, SITE)
                .header(CSRF, "1"),
        ),
        json!({"disabled":true}),
    )
    .await;
    assert_eq!(self_update.status, StatusCode::FORBIDDEN);

    for (disabled, action) in [(true, "disable"), (false, "re-enable")] {
        let changed = submit(&router, access(patch()), json!({"disabled":disabled})).await;
        assert_eq!(changed.status, StatusCode::OK, "{action}: {}", changed.body);
        assert_eq!(changed.body["data"]["disabled"], disabled);
        assert_eq!(changed.body["data"]["role"], "user");
        assert!(!changed.headers.contains_key(SET_COOKIE));
        unauthorized(&empty(&router, request("GET", PROFILE).header(COOKIE, &member)).await);
    }

    for builder in [
        post(&format!("{ACCOUNTS}/invite")),
        post(&format!("{path}/enroll")),
        request("DELETE", &path)
            .header(ORIGIN, SITE)
            .header(CSRF, "1"),
        request("GET", &path),
    ] {
        let hidden = empty(&router, access(builder)).await;
        assert_eq!(hidden.status, StatusCode::NOT_FOUND);
    }
}

#[tokio::test]
async fn browser_admin_keeps_provider_mfa_requirements() {
    let (router, setup, _) = browser(true).await;
    let registered = register(&router, &setup).await;
    let (cookie, _) = session(&registered);
    let owner = registered.body["data"]["user"]["id"].as_str().expect("id");
    let list = empty(
        &router,
        request("GET", ACCOUNTS)
            .header(COOKIE, cookie)
            .header(OWNER, owner),
    )
    .await;
    assert_eq!(list.status, StatusCode::UNAUTHORIZED);
    assert_eq!(list.body["code"], "MFA_ENROLLMENT_REQUIRED");
}

#[tokio::test]
async fn the_browser_reaches_the_vault_and_sharing_routes() {
    let settings = AuthConfig::builder()
        .encryption(
            rsauth::EncryptionConfig::new(rsauth::testing::Fakes::ENCRYPTION_KEY)
                .expect("test encryption key"),
        )
        .public_url(SITE)
        .setup_token(RandomTokens.issue().0.expose())
        .opaque_setup(Fakes::SETUP);
    let settings = settings.build().expect("test config");
    let router = browser_with(unreachable(), settings, &Fakes::new()).await;
    for path in ["vault", "vault/next", "sharing", "sharing/groups"] {
        let response = empty(&router, request("GET", &format!("/web/api/auth/{path}"))).await;
        assert_eq!(response.status, StatusCode::UNAUTHORIZED, "{path}");
        assert!(!response.headers.contains_key(SET_COOKIE));
    }
}

#[tokio::test]
async fn requires_same_origin_and_intent_for_browser_writes() {
    let (router, setup, _) = browser(false).await;
    let registration = register(&router, &setup).await;
    let (cookie, _) = session(&registration);
    let other = "https://other.example.org";
    for builder in [
        request("POST", LOGIN).header(CSRF, "1"),
        request("POST", LOGIN).header(ORIGIN, SITE),
        request("POST", LOGOUT)
            .header(ORIGIN, SITE)
            .header(CSRF, "0"),
        request("POST", LOGOUT)
            .header(ORIGIN, other)
            .header(CSRF, "1"),
        request("PATCH", PROFILE)
            .header(ORIGIN, "https://app.example.org")
            .header(CSRF, "1"),
        request("DELETE", "/web/api/v1/projects/invalid").header(ORIGIN, SITE),
        post(LOGOUT).header(ORIGIN, SITE),
        post(LOGOUT).header(CSRF, "1"),
        request("GET", PROFILE).header(ORIGIN, other),
        request("GET", PROFILE).header("sec-fetch-site", "same-site"),
        request("OPTIONS", LOGOUT)
            .header(ORIGIN, other)
            .header("access-control-request-method", "POST"),
    ] {
        let denied = empty(&router, builder.header(COOKIE, cookie)).await;
        assert_eq!(denied.status, StatusCode::FORBIDDEN);
        assert_eq!(denied.headers[CACHE_CONTROL], "private, no-store");
        assert!(!denied.headers.contains_key(SET_COOKIE));
        assert!(!denied.headers.contains_key(ACCESS_CONTROL_ALLOW_ORIGIN));
        assert_eq!(
            denied.body["requestId"],
            denied.headers[REQUEST_ID_HEADER]
                .to_str()
                .expect("request id")
        );
    }
    let profile = empty(
        &router,
        request("GET", PROFILE)
            .header(COOKIE, cookie)
            .header(ORIGIN, SITE),
    )
    .await;
    assert_eq!(profile.status, StatusCode::OK);
    assert!(!profile.headers.contains_key(ACCESS_CONTROL_ALLOW_ORIGIN));
    let native = empty(&router, request("GET", ME).header(ORIGIN, other)).await;
    assert!(!native.headers.contains_key(ACCESS_CONTROL_ALLOW_ORIGIN));
    let native = empty(&router, request("GET", ME).header(ORIGIN, SITE)).await;
    assert_eq!(native.headers[ACCESS_CONTROL_ALLOW_ORIGIN], SITE);
}

#[tokio::test]
async fn rejects_ambiguous_or_malformed_credentials() {
    let (router, setup, _) = browser(false).await;
    let registration = register(&router, &setup).await;
    let (cookie, token) = session(&registration);
    for builder in [
        request("GET", PROFILE).header(COOKIE, format!("{cookie}; {cookie}")),
        request("GET", PROFILE)
            .header(COOKIE, cookie)
            .header(COOKIE, cookie),
        request("GET", PROFILE)
            .header(COOKIE, cookie)
            .header(AUTHORIZATION, format!("Bearer {token}")),
        request("GET", PROFILE).header(AUTHORIZATION, format!("Bearer {token}")),
        post(LOGIN).header(COOKIE, "__Host-milestones="),
        post(LOGIN).header(COOKIE, "__Host-milestones=invalid"),
        post(LOGIN).header(COOKIE, format!("{cookie}=")),
    ] {
        let denied = empty(&router, builder).await;
        unauthorized(&denied);
        assert!(!denied.headers.contains_key(SET_COOKIE));
    }
    let clear = empty(
        &router,
        post(LOGOUT).header(COOKIE, "__Host-milestones=invalid"),
    )
    .await;
    unauthorized(&clear);
    assert!(
        clear.headers[SET_COOKIE]
            .to_str()
            .expect("cookie")
            .contains("Max-Age=0")
    );
}

#[cfg(feature = "oidc")]
#[path = "oidc.rs"]
mod oidc;

#[cfg(feature = "forward")]
#[path = "forward.rs"]
mod forward;
