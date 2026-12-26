//! Helpers for colocated route tests.

use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use http_body_util::BodyExt;
use milestones_core::{Environment, LogLevel};
use milestones_database::{DbConfig, DbSsl};
use rsauth::testing::Fakes;
use rsauth::{AuthConfig, RsAuth};
use serde_json::Value;
use tower::ServiceExt;

use crate::config::AppConfig;
use crate::{AppDependencies, create_app};

/// Local config whose database is unreachable (port 1), so readiness reports `down`.
pub fn config() -> AppConfig {
    AppConfig {
        environment: Environment::Local,
        host: "127.0.0.1".to_owned(),
        port: 3000,
        log_level: LogLevel::Error,
        cors_allowed_origins: Vec::new(),
        provider: None,
        audit_retention_days: 90,
        attachment_storage_root: None,
        attachment_max_bytes: 25 * 1024 * 1024,
        attachment_owner_max_bytes: None,
        sealed_owner_max_bytes: 128 * 1024 * 1024,
        web_origin: None,
        auto_migrate: false,
        taskies_links_enabled: false,
        taskies_reference_writes_enabled: false,
        taskies_task_creates_enabled: false,
        taskies_task_deletions_enabled: false,
        db: DbConfig {
            host: "127.0.0.1".to_owned(),
            port: 1,
            database: "test".to_owned(),
            username: "postgres".to_owned(),
            password: "postgres".to_owned(),
            ssl: DbSsl::Disabled,
            pool_max: 1,
            connection_timeout: Duration::from_millis(500),
        },
    }
}

pub async fn app_with(config: AppConfig) -> Router {
    let auth_config = AuthConfig::builder()
        .encryption(
            rsauth::EncryptionConfig::new(rsauth::testing::Fakes::ENCRYPTION_KEY)
                .expect("test encryption key"),
        )
        .opaque_setup(Fakes::SETUP)
        .public_url("http://localhost:3000")
        .setup_token("test-only-setup-token")
        .build()
        .expect("auth config");
    let auth = RsAuth::builder()
        .ports(Fakes::new().ports())
        .config(auth_config)
        .build()
        .await
        .expect("in-memory auth");
    let db = milestones_database::create_pool(&config.db);
    create_app(AppDependencies {
        stream_shutdown: Default::default(),
        config,
        db,
        auth,
        attachments: None,
    })
}

pub async fn app() -> Router {
    app_with(config()).await
}

pub struct TestResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Value,
}

pub async fn send(app: Router, request: Request<Body>) -> TestResponse {
    let response = app.oneshot(request).await.expect("infallible router");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    TestResponse {
        status,
        headers,
        body: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    }
}

pub async fn get(app: Router, uri: &str) -> TestResponse {
    let request = Request::builder()
        .uri(uri)
        .body(Body::empty())
        .expect("request");
    send(app, request).await
}
