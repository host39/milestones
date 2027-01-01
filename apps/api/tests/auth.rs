//! The Milestones router with the provider's in-memory and disposable Postgres adapters.

#[path = "auth/assignees.rs"]
mod assignees;
#[path = "auth/assignments.rs"]
mod assignments;
#[path = "auth/attachments.rs"]
mod attachments;
#[path = "auth/backups.rs"]
mod backups;
#[path = "auth/browser.rs"]
mod browser;
#[path = "auth/changes.rs"]
mod changes;
#[path = "auth/comments.rs"]
mod comments;
#[path = "auth/dependencies.rs"]
mod dependencies;
#[path = "auth/device.rs"]
mod device;
#[path = "auth/encrypted.rs"]
mod encrypted;
#[path = "auth/fields.rs"]
mod fields;
#[path = "auth/goals.rs"]
mod goals;
#[path = "auth/jobs.rs"]
mod jobs;
#[path = "auth/labels.rs"]
mod labels;
#[path = "auth/links.rs"]
mod links;
#[path = "auth/mcp.rs"]
mod mcp;
#[path = "auth/moves.rs"]
mod moves;
#[path = "auth/notifications.rs"]
mod notifications;
#[path = "auth/oauth.rs"]
mod oauth;
#[path = "auth/ordering.rs"]
mod ordering;
#[path = "auth/progress.rs"]
mod progress;
#[path = "auth/projects.rs"]
mod projects;
#[path = "auth/providers.rs"]
mod providers;
#[cfg(feature = "mail")]
#[path = "auth/recovery.rs"]
mod recovery;
#[path = "auth/resources.rs"]
mod resources;
#[path = "auth/sealed.rs"]
mod sealed;
#[path = "auth/search.rs"]
mod search;
#[path = "auth/sharing.rs"]
mod sharing;
#[path = "auth/status_updates.rs"]
mod status_updates;
#[path = "auth/stream.rs"]
mod stream;
#[path = "auth/subtasks.rs"]
mod subtasks;
#[path = "auth/tasks.rs"]
mod tasks;
#[path = "auth/views.rs"]
mod views;

use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::header::{AUTHORIZATION, CONTENT_TYPE, WWW_AUTHENTICATE};
use axum::http::{HeaderMap, Request, StatusCode};
use axum::routing::get;
use axum::{Json, Router, middleware};
use http_body_util::BodyExt;
use milestones_api::{AppConfig, AppDependencies, LocalAttachments, create_app};
use milestones_client::Engine;
use milestones_database::{DbPool, Env, operations::migrate};
use milestones_middleware::{Caller, REQUEST_ID_HEADER, request_id};
use rsauth::opaque::{Login, Registration, generate_setup};
use rsauth::ports::{RandomTokens, TokenIssuer};
use rsauth::testing::{FakeOpaque, Fakes};
use rsauth::vault::{
    Access, Header, Keys, OsRandom, RecoveryKey, Secret, VaultError, new_id, unlock,
};
use rsauth::{AuthConfig, BuildError, EncryptionConfig, RsAuth, base64url, bind_to_server};
use serde_json::{Value, json};
use tower::ServiceExt;

/// The address the test clients sign in at.
const SERVER: &str = "https://app.example.org:8443";
const ME: &str = "/api/auth/me";
const PROBE: &str = "/api/test/caller";
const REGISTER_START: &str = "/api/auth/opaque/register/start";
const REGISTER_FINISH: &str = "/api/auth/opaque/register/finish";
const PASSWORD: &str = "a disposable test password";

fn config() -> AppConfig {
    AppConfig::parse(&Env::from([
        ("ENVIRONMENT", "local"),
        ("DB_HOST", "127.0.0.1"),
        ("DB_PORT", "1"),
        ("DB_NAME", "test"),
        ("DB_USER", "postgres"),
        ("DB_PASSWORD", "test"),
    ]))
    .expect("test config")
}

fn app(db: DbPool, auth: &RsAuth) -> Router {
    app_with_storage(db, auth, None, config())
}

fn app_with_storage(
    db: DbPool,
    auth: &RsAuth,
    files: Option<(Arc<LocalAttachments>, u64)>,
    mut config: AppConfig,
) -> Router {
    let attachments = files.map(|(storage, limit)| {
        config.attachment_max_bytes = limit;
        storage
    });

    let probe = Router::new()
        .route(
            PROBE,
            get(|caller: Caller| async move { Json(caller.user_id.to_string()) }),
        )
        .layer(auth.guard())
        .layer(middleware::from_fn(request_id));

    create_app(AppDependencies {
        stream_shutdown: Default::default(),
        config,
        db,
        auth: auth.clone(),
        attachments,
    })
    .merge(probe)
}

pub(crate) struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: Value,
}

fn request(method: &str, path: &str) -> axum::http::request::Builder {
    Request::builder()
        .method(method)
        .uri(path)
        .extension(ConnectInfo(SocketAddr::from(([192, 0, 2, 1], 3000))))
}

async fn send(router: &Router, request: Request<Body>) -> Reply {
    let response = router
        .clone()
        .oneshot(request)
        .await
        .expect("valid request");
    let (parts, body) = response.into_parts();
    let bytes = body.collect().await.expect("response body").to_bytes();
    Reply {
        status: parts.status,
        headers: parts.headers,
        body: if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).expect("JSON response")
        },
    }
}

async fn read(router: &Router, path: &str, token: Option<&str>) -> Reply {
    let mut request = request("GET", path);
    if let Some(token) = token {
        request = request.header(AUTHORIZATION, format!("Bearer {token}"));
    }
    send(router, request.body(Body::empty()).expect("GET request")).await
}

async fn post(router: &Router, path: &str, body: Value, status: StatusCode) -> Value {
    let request = request("POST", path)
        .header(CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .expect("POST request");
    let response = send(router, request).await;
    assert_eq!(response.status, status, "{path}");
    response.body
}

fn data<'a>(response: &'a Value, field: &str) -> &'a str {
    response["data"][field].as_str().expect(field)
}

fn unauthorized(response: &Reply) {
    assert_eq!(response.status, StatusCode::UNAUTHORIZED);
    assert_eq!(response.headers[WWW_AUTHENTICATE], "Bearer");
    assert_eq!(response.body["code"], "UNAUTHORIZED");
    let request_id = response.headers[REQUEST_ID_HEADER]
        .to_str()
        .expect("request id header");
    assert!(!request_id.is_empty());
    assert_eq!(response.body["requestId"], request_id);
}

#[tokio::test]
async fn mounts_public_and_guarded_provider_routes() {
    let setup = RandomTokens.issue().0;
    let config = AuthConfig::builder()
        .encryption(
            rsauth::EncryptionConfig::new(rsauth::testing::Fakes::ENCRYPTION_KEY)
                .expect("test encryption key"),
        )
        .public_url(SERVER)
        .setup_token(setup.expose())
        .opaque_setup(Fakes::SETUP)
        .build()
        .expect("fake configuration");
    let fakes = Fakes::new();
    let auth = RsAuth::builder()
        .ports(fakes.ports())
        .config(config)
        .build()
        .await
        .expect("fake provider");
    let db = DbPool::connect_lazy("postgres://postgres:test@127.0.0.1:1/test").expect("test pool");
    let router = app(db.clone(), &auth);

    assert_eq!(read(&router, "/health", None).await.status, StatusCode::OK);
    assert_eq!(
        read(&router, "/web/api/auth/setup", None).await.status,
        StatusCode::NOT_FOUND
    );
    let setup_status = read(&router, "/api/auth/setup", None).await;
    assert_eq!(setup_status.status, StatusCode::OK);
    assert_eq!(setup_status.body["data"]["needsSetup"], true);

    let openapi = read(&router, "/doc", None).await;
    assert_eq!(openapi.status, StatusCode::OK);
    assert_eq!(
        openapi.body["paths"][ME]["get"]["security"],
        json!([{ "bearerAuth": [] }])
    );
    assert_eq!(
        openapi.body["components"]["securitySchemes"]["bearerAuth"]["scheme"],
        "bearer"
    );

    let request = request("GET", ME)
        .header(REQUEST_ID_HEADER, "anonymous-me")
        .body(Body::empty())
        .expect("GET request");
    let anonymous = send(&router, request).await;
    unauthorized(&anonymous);
    assert_eq!(anonymous.headers[REQUEST_ID_HEADER], "anonymous-me");
    unauthorized(&read(&router, "/api/admin/users", None).await);
    unauthorized(&read(&router, PROBE, None).await);

    guarded_routes(&router, &openapi.body).await;
    let devices = device::over(db, &auth, router.clone());
    guarded_device_routes(&devices, &device::openapi()).await;

    let started = post(
        &router,
        REGISTER_START,
        json!({ "username": "root", "registrationRequest": base64url::encode(&FakeOpaque::request()) }),
        StatusCode::OK,
    )
    .await;
    let registered = post(
        &router,
        REGISTER_FINISH,
        json!({
            "registration": data(&started, "registration"),
            "displayName": "Root",
            "setupToken": setup.expose(),
            "registrationRecord": base64url::encode(&FakeOpaque::upload(PASSWORD)),
        }),
        StatusCode::CREATED,
    )
    .await;
    let token = data(&registered, "token");
    let probe = read(&router, PROBE, Some(token)).await;
    assert_eq!(probe.status, StatusCode::OK);
    assert_eq!(probe.body, registered["data"]["user"]["id"]);
    stream::identity(&auth, &fakes, token).await;
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn rejects_malformed_requests(pool: DbPool) {
    let (router, user, root) = resources::sessions(pool).await;
    // Access checks precede some validation. Give the caller the three IDs the cases use.
    backups::seed_validation_projects(&router, &user, &root).await;
    let token = data(&root, "token");
    assignments::invalid(&router, token).await;
    backups::disabled(&router, token).await;
    dependencies::invalid(&router, token).await;
    fields::invalid(&router, token).await;
    goals::invalid(&router, token).await;
    labels::invalid(&router, token).await;
    links::invalid(&router, token).await;
    ordering::invalid(&router, token).await;
    projects::invalid(&router, token).await;
    search::invalid(&router, token).await;
    tasks::invalid(&router, token).await;
    views::invalid(&router, token).await;
    subtasks::invalid(&router, token).await;
}

async fn guarded_routes(router: &Router, openapi: &Value) {
    backups::anonymous(router, openapi).await;
    changes::anonymous(router, openapi).await;
    jobs::anonymous(router, openapi).await;
    providers::anonymous(router, openapi).await;
    sealed::anonymous(router, openapi).await;
    sealed_file_contracts(openapi);
    sealed_sharing_contracts(openapi);
    stream::anonymous(router, openapi).await;
}

async fn guarded_device_routes(router: &Router, openapi: &Value) {
    assignments::anonymous(router, openapi).await;
    file_contracts(router, openapi).await;
    dependencies::anonymous(router, openapi).await;
    fields::anonymous(router, openapi).await;
    goals::anonymous(router, openapi).await;
    labels::anonymous(router, openapi).await;
    links::anonymous(router, openapi).await;
    ordering::anonymous(router, openapi).await;
    projects::anonymous(router, openapi).await;
    search::anonymous(router, openapi).await;
    tasks::anonymous(router, openapi).await;
    views::anonymous(router, openapi).await;
    subtasks::anonymous(router, openapi).await;
    progress::anonymous(router, openapi).await;
    providers::anonymous_device(router, openapi).await;
}

async fn file_contracts(router: &Router, openapi: &Value) {
    const TASK: &str = "/api/v1/projects/{projectId}/tasks/{taskId}";
    const ID: &str = "018d0000-0000-7000-8000-000000000001";
    for parent in [
        "/api/v1/goals/{goalId}".to_owned(),
        TASK.to_owned(),
        format!("{TASK}/subtasks/{{subtaskId}}"),
    ] {
        let collection = format!("{parent}/attachments");
        let item = format!("{collection}/{{attachmentId}}");
        let path = collection
            .replace("{goalId}", ID)
            .replace("{taskId}", ID)
            .replace("{projectId}", ID)
            .replace("{subtaskId}", ID);
        resources::guarded_methods(router, openapi, &path, &collection, &["get"]).await;
        resources::guarded_methods(
            router,
            openapi,
            &format!("{path}/{ID}"),
            &item,
            &["patch", "delete"],
        )
        .await;
        assert!(openapi["paths"][&collection].get("post").is_none());
        assert!(openapi["paths"][&item].get("get").is_none());
    }
    let schemas = &openapi["components"]["schemas"];
    assert!(schemas.get("UploadAttachment").is_none());
    assert_eq!(
        schemas["PatchAttachmentRequest"]["additionalProperties"],
        false
    );
}

fn sealed_file_contracts(openapi: &Value) {
    let paths = &openapi["paths"];
    let upload = &paths["/api/v1/sealed/spaces/{spaceId}/files"]["post"];
    assert!(upload["requestBody"]["content"]["application/octet-stream"].is_object());
    assert!(upload["responses"]["201"].is_object());
    assert!(upload["responses"]["413"].is_object());
    let download = &paths["/api/v1/sealed/files/{fileId}"]["get"];
    assert!(download["responses"]["200"]["content"]["application/octet-stream"].is_object());
}

fn sealed_sharing_contracts(openapi: &Value) {
    let paths = &openapi["paths"];
    assert!(paths.get("/api/v1/sealed/spaces/{spaceId}").is_none());
    assert!(
        paths
            .get("/api/v1/sealed/spaces/{spaceId}/members")
            .is_none()
    );
    let member = &paths["/api/v1/sealed/spaces/{spaceId}/members/{accountId}"];
    assert!(member["patch"].is_object());
    assert!(member["delete"]["responses"]["403"].is_object());
    let schemas = &openapi["components"]["schemas"];
    assert!(schemas["SaveSealedRequest"]["properties"]["sharing"].is_object());
}

async fn register(router: &Router, username: &str, setup: Option<&str>) -> Value {
    let (registration, registration_request) =
        Registration::start(PASSWORD, rsauth::Password::DEFAULT_MIN_CHARS)
            .expect("start registration");
    let started = post(
        router,
        REGISTER_START,
        json!({ "username": username, "registrationRequest": base64url::encode(&registration_request) }),
        StatusCode::OK,
    )
    .await;
    let response =
        base64url::decode(data(&started, "registrationResponse")).expect("registration response");
    let upload = registration
        .finish(PASSWORD, &response)
        .expect("finish registration");
    post(
        router,
        REGISTER_FINISH,
        json!({
            "registration": data(&started, "registration"),
            "displayName": username,
            "setupToken": setup,
            "registrationRecord": base64url::encode(&upload.upload),
        }),
        StatusCode::CREATED,
    )
    .await
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn signs_in_and_revokes_postgres_sessions(pool: DbPool) {
    let setup = RandomTokens.issue().0;
    let encryption_key = RandomTokens.issue().0;
    let config = AuthConfig::builder()
        .encryption(
            rsauth::EncryptionConfig::new(rsauth::testing::Fakes::ENCRYPTION_KEY)
                .expect("test encryption key"),
        )
        .public_url(SERVER)
        .setup_token(setup.expose())
        .opaque_setup(generate_setup())
        .encryption(EncryptionConfig::new(encryption_key.expose()).expect("encryption key"))
        .build()
        .expect("provider configuration");
    let unmigrated = RsAuth::builder()
        .pool(pool.clone())
        .config(config.clone())
        .build()
        .await;
    assert!(matches!(unmigrated, Err(BuildError::SchemaOutdated { .. })));
    migrate::prepare(&pool, true)
        .await
        .expect("migrate database");
    let auth = RsAuth::builder()
        .pool(pool.clone())
        .config(config)
        .build()
        .await
        .expect("Postgres provider");
    let router = app(pool.clone(), &auth);

    let registered = register(&router, "root", Some(setup.expose())).await;
    assert_eq!(registered["data"]["user"]["role"], "administrator");

    let (_, registration_request) =
        Registration::start(PASSWORD, rsauth::Password::DEFAULT_MIN_CHARS)
            .expect("start registration");
    let closed = post(
        &router,
        REGISTER_START,
        json!({ "username": "other", "registrationRequest": base64url::encode(&registration_request) }),
        StatusCode::FORBIDDEN,
    )
    .await;
    assert_eq!(closed["code"], "REGISTRATION_CLOSED");

    let signed_in = login(&router, "root", PASSWORD).await;
    let token = data(&signed_in, "token");
    let principal = auth
        .service()
        .verify(token)
        .await
        .expect("session principal");
    let owner = principal.user_id.as_uuid().to_string();

    let profile = read(&router, ME, Some(token)).await;
    assert_eq!(profile.status, StatusCode::OK);
    assert_eq!(profile.body["data"]["id"], owner);
    assert_eq!(profile.body["data"]["id"], registered["data"]["user"]["id"]);
    let probe = read(&router, PROBE, Some(token)).await;
    assert_eq!(probe.status, StatusCode::OK);
    assert_eq!(probe.body, owner);

    let request = request("POST", "/api/auth/logout")
        .header(AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::empty())
        .expect("logout request");
    assert_eq!(send(&router, request).await.status, StatusCode::NO_CONTENT);
    unauthorized(&read(&router, ME, Some(token)).await);
    unauthorized(&read(&router, PROBE, Some(token)).await);
    unauthorized(&read(&router, "/api/v1/sealed/spaces", Some(token)).await);
    let devices = device::over(pool, &auth, router);
    for path in [
        goals::COLLECTION,
        labels::COLLECTION,
        projects::COLLECTION,
        tasks::COLLECTION,
        views::COLLECTION,
        subtasks::COLLECTION,
    ] {
        unauthorized(&read(&devices, path, Some(token)).await);
    }
}

async fn login(router: &Router, username: &str, password: &str) -> Value {
    login_with_export_key(router, username, password).await.0
}

async fn login_with_export_key(
    router: &Router,
    username: &str,
    password: &str,
) -> (Value, zeroize::Zeroizing<Vec<u8>>) {
    let (login, login_request) = Login::start(password).expect("start login");
    let started = post(
        router,
        "/api/auth/opaque/login/start",
        json!({ "username": username, "credentialRequest": base64url::encode(&login_request) }),
        StatusCode::OK,
    )
    .await;
    let response =
        base64url::decode(data(&started, "credentialResponse")).expect("credential response");
    let proof = login.finish(password, &response).expect("finish login");
    let session = post(
        router,
        "/api/auth/opaque/login/finish",
        json!({
            "login": data(&started, "login"),
            "credentialFinalization": base64url::encode(&proof.finalization),
            "serverProof": bind_to_server(SERVER, &base64url::encode(&proof.session_key)).expect("valid server URL"),
        }),
        StatusCode::OK,
    )
    .await;
    (session, proof.export_key)
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn administrator_reset_revokes_sessions_and_allows_opaque_reenrollment(pool: DbPool) {
    let (router, user, admin) = resources::raw_sessions(pool).await;
    let id = user["data"]["user"]["id"].as_str().expect("user id");
    let (_, initial_export) = login_with_export_key(&router, "gardener", PASSWORD).await;
    let (device, _) = encrypted::start(&encrypted::line(&router, &user, false), &user).await;
    let keys = Keys::generate(&mut OsRandom);
    let recovery = RecoveryKey::generate(&mut OsRandom);
    let recovery_id = new_id(&mut OsRandom);
    let password_id = new_id(&mut OsRandom);
    let slots = vec![
        keys.recovery(&mut OsRandom, &recovery_id, "", &recovery)
            .expect("recovery slot"),
        keys.password(&mut OsRandom, &password_id, "", &initial_export)
            .expect("password slot"),
    ];
    let expected_key = keys.kid().to_string();
    device
        .only_my_devices(keys, slots)
        .await
        .expect("private vault");
    let title = "Private plans survive account recovery";
    let project = encrypted::create(&device, projects::COLLECTION, json!({"title":title})).await;
    let project_path = format!("{}/{project}", projects::COLLECTION);
    drop(device);

    let path = format!("/api/admin/users/{id}/enroll");
    let reset = |session| {
        let client = resources::Client {
            router: &router,
            token: session,
        };
        let path = &path;
        async move { client.write("POST", path, None, Value::Null).await }
    };
    let token = data(&user, "token");
    assert_eq!(reset(token).await.status, StatusCode::FORBIDDEN);
    let response = reset(data(&admin, "token")).await;
    assert_eq!(response.status, StatusCode::OK);
    unauthorized(&read(&router, ME, Some(token)).await);
    unauthorized(&read(&router, "/api/v1/sealed/spaces", Some(token)).await);

    let password = "another disposable password";
    let (registration, request) =
        Registration::start(password, rsauth::Password::DEFAULT_MIN_CHARS)
            .expect("start enrollment");
    let started = post(
        &router,
        "/api/auth/opaque/enroll/start",
        json!({
            "enrollment": data(&response.body, "enrollment"),
            "registrationRequest": base64url::encode(&request)
        }),
        StatusCode::OK,
    )
    .await;
    let reply = base64url::decode(data(&started, "registrationResponse")).expect("response");
    let upload = registration.finish(password, &reply).expect("enrollment");
    post(
        &router,
        "/api/auth/opaque/enroll/finish",
        json!({
            "registration": data(&started, "registration"),
            "registrationRecord": base64url::encode(&upload.upload)
        }),
        StatusCode::OK,
    )
    .await;
    let (signed_in, export) = login_with_export_key(&router, "gardener", password).await;
    let signed_token = data(&signed_in, "token");
    let profile = read(&router, ME, Some(signed_token)).await;
    assert_eq!(profile.body["data"]["id"], id);

    let line = encrypted::line(&router, &signed_in, false);
    let me = encrypted::me(&signed_in);
    let locked = Engine::connect(line.clone(), me.clone(), None, None).await;
    assert_eq!(
        locked.err().map(|error| error.code()).as_deref(),
        Some("ENCRYPTION_LOCKED")
    );
    let fetched = read(&router, "/api/auth/vault", Some(signed_token)).await;
    assert_eq!(fetched.status, StatusCode::OK, "{}", fetched.body);
    let vault: Header =
        serde_json::from_value(fetched.body["data"].clone()).expect("private vault");
    assert_eq!(vault.kid, expected_key);
    assert_eq!(vault.access(), Access::EndToEnd);
    let stale = vault.password().expect("old password slot");
    assert_eq!(stale.id, password_id);
    assert!(stale.stale);
    assert_eq!(
        unlock(&vault, &password_id, &Secret::Password(&export), None).err(),
        Some(VaultError::StalePassword)
    );

    let recovered = unlock(&vault, &recovery_id, &Secret::RecoveryKey(&recovery), None)
        .expect("the existing recovery key still opens the vault");
    let device = Engine::open(line, me, recovered, None)
        .await
        .expect("open the recovered planning data");
    let opened = encrypted::ask(&device, "GET", &project_path, "", Value::Null).await;
    assert_eq!(data(&opened, "title"), title);
    let renewed = device
        .change_vault(|change, keys| {
            let slot = keys.password(&mut OsRandom, &password_id, &stale.label, &export)?;
            Ok(change.replace(slot))
        })
        .await
        .expect("renew the password slot from the recovered device");
    assert_eq!(renewed.kid, expected_key);
    assert_eq!(renewed.epoch, vault.epoch + 1);
    assert_eq!(renewed.access(), Access::EndToEnd);
    let slot = renewed.password().expect("updated password slot");
    assert_eq!(slot.id, password_id);
    assert!(!slot.stale);

    let (fresh, fresh_export) = login_with_export_key(&router, "gardener", password).await;
    let reopened = unlock(
        &renewed,
        &password_id,
        &Secret::Password(&fresh_export),
        Some(renewed.epoch),
    )
    .expect("a fresh login opens the renewed slot");
    let fresh_device = Engine::open(
        encrypted::line(&router, &fresh, false),
        encrypted::me(&fresh),
        reopened,
        None,
    )
    .await
    .expect("reopen the same planning data after login");
    let same_project = encrypted::ask(&fresh_device, "GET", &project_path, "", Value::Null).await;
    assert_eq!(data(&same_project, "title"), title);
}
