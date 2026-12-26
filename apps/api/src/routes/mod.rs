//! Route modules. Each exposes `router()` with its OpenAPI-documented handlers; mount it here.

mod attachments;
mod audit;
mod backups;
pub mod docs;
pub mod health;
mod jobs;
pub(crate) mod mcp;
mod providers;
mod reads;
mod sealed;
mod stream;
mod taskies;
mod write;

use std::sync::Arc;

use axum::extract::DefaultBodyLimit;
use axum::http::header::{CACHE_CONTROL, HeaderValue};
use axum::middleware::{from_fn, from_fn_with_state, map_response};
use axum::response::Response;
use milestones_middleware::{StreamVerifier, deadline};
use milestones_planning::Planning;
use rsauth::{Role, RsAuth};
use tokio::sync::watch;
use utoipa::OpenApi;
use utoipa_axum::router::OpenApiRouter;

use crate::config::AppState;
use crate::routes::docs::ApiDoc;
use crate::sealed::{Encryption, plaintext_only};

/// Every documented route, collected into one router plus the OpenAPI document.
pub fn router(
    auth: &RsAuth,
    planning: Planning,
    encryption: Arc<Encryption>,
    shutdown: watch::Sender<bool>,
    pool_size: u32,
) -> OpenApiRouter<AppState> {
    let providers = providers::router().merge(providers::chat::router(
        StreamVerifier::new(auth),
        shutdown.clone(),
    ));
    let stream = stream::router(StreamVerifier::new(auth), shutdown);

    // Backups and model replies bound their own time and may outlast the deadline.
    let slow = backups::router().merge(providers);
    let small = milestones_planning::router()
        .with_state(planning)
        .route_layer(from_fn_with_state(
            reads::Limits::new(pool_size),
            reads::limit,
        ))
        .merge(stream)
        .merge(mcp::settings::router())
        .merge(taskies::router())
        .route_layer(from_fn(deadline))
        .merge(slow)
        .route_layer(from_fn_with_state(Arc::clone(&encryption), plaintext_only))
        .merge(sealed::router());
    let uploads = attachments::router()
        .merge(backups::uploads())
        .route_layer(from_fn_with_state(encryption, plaintext_only))
        .merge(sealed::uploads());
    let writes = || from_fn_with_state(StreamVerifier::new(auth), write::authorize);

    // utoipa fills `info.license` from the workspace `license` in Cargo.toml.
    OpenApiRouter::with_openapi(ApiDoc::openapi())
        .merge(
            health::router()
                .merge(taskies::capability_router().route_layer(map_response(private)))
                .merge(
                    jobs::router()
                        .merge(audit::router())
                        .route_layer(auth.guard().require(Role::Administrator))
                        .route_layer(map_response(private)),
                )
                .route_layer(from_fn(deadline)),
        )
        .merge(
            small
                .route_layer(DefaultBodyLimit::max(64 * 1024))
                .route_layer(writes())
                .route_layer(auth.guard())
                // The guard reads the body first, so the largest limit in here is also outside.
                .route_layer(DefaultBodyLimit::max(80 * 1024))
                .merge(
                    // Each handler reads its body with a limit and a deadline of its own. The
                    // write transaction then checks the session again.
                    uploads
                        .route_layer(writes())
                        .route_layer(auth.guard().stream()),
                )
                .route_layer(map_response(private)),
        )
        .nest("/api", auth.router().layer(from_fn(deadline)))
}

async fn private(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    response
}
