//! Route modules. Each exposes `router()` with its OpenAPI-documented handlers; mount it here.

mod activity;
mod assignments;
mod attachments;
mod audit;
mod backups;
mod changes;
mod dependencies;
pub mod docs;
mod field_options;
mod field_values;
mod fields;
mod goals;
pub mod health;
mod input;
mod iterations;
mod jobs;
mod labels;
mod links;
mod ordering;
mod planning;
mod progress;
mod projects;
mod providers;
mod search;
mod stream;
mod tasks;
mod views;

use axum::extract::DefaultBodyLimit;
use axum::http::header::{CACHE_CONTROL, HeaderName, HeaderValue};
use axum::middleware::map_response;
use axum::response::Response;
use milestones_middleware::StreamVerifier;
use rsauth::{Role, RsAuth};
use tokio::sync::watch;
use utoipa::OpenApi;
use utoipa_axum::router::OpenApiRouter;

use crate::config::AppState;
use crate::routes::docs::ApiDoc;

const OWNER_HEADER: HeaderName = HeaderName::from_static("x-milestones-owner");

/// Every documented route, collected into one router plus the OpenAPI document.
pub fn router(
    auth: &RsAuth,
    stream_shutdown: Option<watch::Sender<bool>>,
) -> OpenApiRouter<AppState> {
    let mut changes = changes::router();
    let mut providers = providers::router();
    if let Some(shutdown) = stream_shutdown {
        providers = providers.merge(providers::chat::router(
            StreamVerifier::new(auth),
            shutdown.clone(),
        ));
        changes = changes.merge(stream::router(StreamVerifier::new(auth), shutdown));
    }

    // utoipa fills `info.license` from the workspace `license` in Cargo.toml.
    OpenApiRouter::with_openapi(ApiDoc::openapi())
        .merge(health::router())
        .merge(
            jobs::router()
                .merge(audit::router())
                .route_layer(auth.guard().require(Role::Administrator))
                .route_layer(map_response(private)),
        )
        .merge(
            goals::router()
                .merge(activity::router())
                .merge(fields::router())
                .merge(field_options::router())
                .merge(iterations::router())
                .merge(field_values::router())
                .merge(labels::router())
                .merge(links::router())
                .merge(assignments::router())
                .merge(attachments::router())
                .merge(backups::router())
                .merge(changes)
                .merge(dependencies::router())
                .merge(planning::router())
                .merge(progress::router())
                .merge(projects::router())
                .merge(providers)
                .merge(search::router())
                .merge(tasks::router())
                .merge(views::router())
                .merge(ordering::router())
                .route_layer(DefaultBodyLimit::max(64 * 1024))
                .route_layer(auth.guard())
                .route_layer(map_response(private)),
        )
        .nest("/api", auth.router())
}

async fn private(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    response
}
