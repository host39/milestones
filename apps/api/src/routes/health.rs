//! Health routes: API info, liveness, and readiness (database connectivity).

use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::{Extension, Json};
use milestones_contracts::{HealthResponse, ReadyResponse, RootResponse};
use tokio::sync::Mutex;
use tokio::time::Instant;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::config::AppState;

const READINESS_LIFETIME: Duration = Duration::from_secs(1);

#[derive(Default)]
struct Readiness(Mutex<Option<(Instant, bool)>>);

impl Readiness {
    async fn check(&self, ping: impl Future<Output = bool>) -> bool {
        let mut cached = self.0.lock().await;
        if let Some((at, ready)) = *cached
            && at.elapsed() < READINESS_LIFETIME
        {
            return ready;
        }
        let ready = ping.await;
        *cached = Some((Instant::now(), ready));
        ready
    }
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(root))
        .routes(routes!(health))
        .routes(routes!(ready))
        .layer(Extension(Arc::new(Readiness::default())))
}

#[utoipa::path(
    get,
    path = "/",
    tag = "health",
    responses((status = OK, description = "API info", body = RootResponse))
)]
pub async fn root() -> Json<RootResponse> {
    Json(RootResponse {
        status: "ok".to_owned(),
    })
}

#[utoipa::path(
    get,
    path = "/health",
    tag = "health",
    responses((status = OK, description = "Liveness check", body = HealthResponse))
)]
pub async fn health() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "healthy".to_owned(),
    })
}

#[utoipa::path(
    get,
    path = "/health/ready",
    tag = "health",
    responses(
        (status = OK, description = "Readiness check: database connectivity", body = ReadyResponse),
        (status = SERVICE_UNAVAILABLE, description = "Service unavailable", body = ReadyResponse)
    )
)]
async fn ready(
    State(state): State<AppState>,
    Extension(readiness): Extension<Arc<Readiness>>,
) -> (StatusCode, Json<ReadyResponse>) {
    if readiness.check(milestones_database::ping(&state.db)).await {
        let body = ReadyResponse {
            status: "healthy".to_owned(),
            database: "up".to_owned(),
        };
        (StatusCode::OK, Json(body))
    } else {
        let body = ReadyResponse {
            status: "unhealthy".to_owned(),
            database: "down".to_owned(),
        };
        (StatusCode::SERVICE_UNAVAILABLE, Json(body))
    }
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::header::STRICT_TRANSPORT_SECURITY;
    use axum::http::{Request, StatusCode};
    use milestones_core::Environment;
    use milestones_database::{DbConfig, Env};
    use milestones_middleware::REQUEST_ID_HEADER;
    use serde_json::json;

    use crate::helpers::testing::{app, app_with, config, get, send};
    use crate::routes::health::{READINESS_LIFETIME, Readiness};

    #[tokio::test]
    async fn readiness_reuses_recent_results_and_refreshes_expired_ones() {
        let readiness = Readiness::default();
        assert!(readiness.check(async { true }).await);
        assert!(readiness.check(async { panic!("cached readiness") }).await);
        {
            let mut cached = readiness.0.lock().await;
            cached.as_mut().unwrap().0 -= READINESS_LIFETIME;
        }
        assert!(!readiness.check(async { false }).await);
        assert!(!readiness.check(async { panic!("cached outage") }).await);
    }

    #[tokio::test]
    async fn root_returns_api_info() {
        let response = get(app().await, "/").await;
        assert_eq!(response.status, StatusCode::OK);
        assert_eq!(response.body, json!({ "status": "ok" }));
        assert_eq!(
            response.headers[STRICT_TRANSPORT_SECURITY],
            "max-age=31536000"
        );
    }

    #[tokio::test]
    async fn production_hides_api_docs_and_still_sets_transport_policy() {
        let mut production = config();
        production.environment = Environment::Production;
        let app = app_with(production).await;
        for path in ["/doc", "/ui", "/ui/init.js"] {
            let response = get(app.clone(), path).await;
            assert_eq!(response.status, StatusCode::NOT_FOUND);
            assert_eq!(
                response.headers[STRICT_TRANSPORT_SECURITY],
                "max-age=31536000"
            );
        }
    }

    #[tokio::test]
    async fn health_returns_healthy_status() {
        let response = get(app().await, "/health").await;
        assert_eq!(response.status, StatusCode::OK);
        assert_eq!(response.body, json!({ "status": "healthy" }));
    }

    #[tokio::test]
    async fn ready_returns_503_when_the_database_is_unreachable() {
        let response = get(app().await, "/health/ready").await;
        assert_eq!(response.status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            response.body,
            json!({ "status": "unhealthy", "database": "down" })
        );
    }

    #[tokio::test]
    #[ignore = "requires Postgres; see the local checks in CLAUDE.md"]
    async fn ready_returns_healthy_when_the_database_is_reachable() {
        let db = DbConfig::parse(&Env::load()).expect("DB_* variables are set");
        let response = get(
            app_with(crate::AppConfig { db, ..config() }).await,
            "/health/ready",
        )
        .await;
        assert_eq!(response.status, StatusCode::OK);
        assert_eq!(
            response.body,
            json!({ "status": "healthy", "database": "up" })
        );
    }

    #[tokio::test]
    async fn echoes_the_incoming_request_id() {
        let request = Request::builder()
            .uri("/health")
            .header(REQUEST_ID_HEADER, "ray-health")
            .body(Body::empty())
            .expect("request");
        let response = send(app().await, request).await;
        assert_eq!(response.headers[REQUEST_ID_HEADER], "ray-health");
    }

    #[tokio::test]
    async fn unknown_routes_return_the_error_envelope() {
        let response = get(app().await, "/missing").await;
        assert_eq!(response.status, StatusCode::NOT_FOUND);
        assert_eq!(response.body["error"], "Not found");
        assert_eq!(response.body["code"], "NOT_FOUND");
        assert!(response.body["requestId"].is_string());
    }
}
