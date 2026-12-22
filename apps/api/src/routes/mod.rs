//! Route modules. Each exposes `router()` with its OpenAPI-documented handlers; mount it here.

mod access;
mod activity;
mod assignees;
mod assignments;
mod attachments;
mod audit;
mod backups;
mod changes;
mod comments;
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
pub(crate) mod mcp;
mod notifications;
mod ordering;
mod planning;
mod progress;
mod projects;
mod providers;
mod search;
mod sharing;
mod status_updates;
mod stream;
mod taskies;
mod tasks;
mod views;

use axum::extract::{DefaultBodyLimit, Request};
use axum::http::StatusCode;
use axum::http::header::{CACHE_CONTROL, HeaderName, HeaderValue};
use axum::middleware::{Next, from_fn, map_response};
use axum::response::Response;
use milestones_middleware::{Caller, HttpError, StreamVerifier, deadline};
use rsauth::{Role, RsAuth};
use tokio::sync::watch;
use utoipa::OpenApi;
use utoipa_axum::router::OpenApiRouter;

use crate::config::AppState;
use crate::routes::docs::ApiDoc;

const OWNER_HEADER: HeaderName = HeaderName::from_static("x-milestones-owner");

/// Every documented route, collected into one router plus the OpenAPI document.
pub fn router(auth: &RsAuth, shutdown: watch::Sender<bool>) -> OpenApiRouter<AppState> {
    let providers = providers::router().merge(providers::chat::router(
        StreamVerifier::new(auth),
        shutdown.clone(),
    ));
    let changes = changes::router().merge(stream::router(StreamVerifier::new(auth), shutdown));

    // Uploads, imports and model replies bound their own time and may outlast the deadline.
    let slow = attachments::router()
        .merge(backups::router())
        .merge(providers);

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
            goals::router()
                .merge(activity::router())
                .merge(fields::router())
                .merge(field_options::router())
                .merge(iterations::router())
                .merge(field_values::router())
                .merge(labels::router())
                .merge(links::router())
                .merge(mcp::settings::router())
                .merge(assignees::router())
                .merge(assignments::router())
                .merge(changes)
                .merge(comments::router())
                .merge(dependencies::router())
                .merge(notifications::router())
                .merge(planning::router())
                .merge(progress::router())
                .merge(projects::router())
                .merge(search::router())
                .merge(sharing::router())
                .merge(status_updates::router())
                .merge(taskies::router())
                .merge(tasks::router())
                .merge(views::router())
                .merge(ordering::router())
                .route_layer(from_fn(deadline))
                .merge(slow)
                .route_layer(DefaultBodyLimit::max(64 * 1024))
                .route_layer(auth.guard())
                .route_layer(map_response(private)),
        )
        .nest("/api", auth.router().layer(from_fn(deadline)))
}

// A browser tab can only narrow the identity established by the RSAuth guard.
async fn check_expected_owner(
    caller: Caller,
    request: Request,
    next: Next,
) -> Result<Response, HttpError> {
    let headers = request.headers();
    if headers.contains_key(&OWNER_HEADER)
        && !headers
            .get_all(&OWNER_HEADER)
            .iter()
            .eq([caller.user_id.to_string().as_str()])
    {
        return Err(HttpError::Status {
            status: StatusCode::PRECONDITION_FAILED,
            message: "The signed-in account has changed. Check your account and try again.",
            code: "ACCOUNT_CHANGED",
        });
    }
    Ok(next.run(request).await)
}

async fn private(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    response
}
