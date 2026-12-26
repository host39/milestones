//! The planning routes over the core services.
//!
//! The server mounts [`router`] behind its sign-in guard, over the PostgreSQL repositories. A
//! device that unlocked an encrypted account mounts the same router over the records it decrypted
//! (`packages/device`), so both answer alike. Nothing here knows which of the two it runs on.

pub mod access;
mod activity;
mod assignees;
mod assignments;
pub mod assistant;
pub mod attachments;
pub mod changes;
mod comments;
mod dependencies;
mod field_options;
mod field_values;
mod fields;
mod goals;
pub mod input;
mod iterations;
mod labels;
pub mod links;
mod notifications;
mod open_tasks;
mod ordering;
mod progress;
mod projects;
mod search;
pub mod sharing;
mod state;
mod status_updates;
mod tasks;
mod views;

use axum::extract::{DefaultBodyLimit, Request};
use axum::http::StatusCode;
use axum::http::header::HeaderName;
use axum::middleware::Next;
use axum::response::Response;
use milestones_core::domains::hierarchy::MAX_PLANNING_TEXT_BYTES;
use milestones_middleware::{Caller, HttpError};
use utoipa_axum::router::OpenApiRouter;

pub use crate::state::Planning;

pub const OWNER_HEADER: HeaderName = HeaderName::from_static("x-milestones-owner");

fn text_body_limit(fields: usize) -> DefaultBodyLimit {
    // JSON can encode one UTF-8 byte as a six-byte escape. Leave room for the title and metadata.
    const JSON_ESCAPE_BYTES: usize = 6;
    const METADATA_BYTES: usize = 4 * 1024;
    DefaultBodyLimit::max(fields * MAX_PLANNING_TEXT_BYTES * JSON_ESCAPE_BYTES + METADATA_BYTES)
}

/// Every planning route, without a sign-in check: the caller of this function adds it.
pub fn router() -> OpenApiRouter<Planning> {
    goals::router()
        .merge(activity::router())
        .merge(fields::router())
        .merge(field_options::router())
        .merge(iterations::router())
        .merge(field_values::router())
        .merge(labels::router())
        .merge(links::router())
        .merge(assignees::router())
        .merge(assignments::router())
        .merge(assistant::router())
        .merge(attachments::router())
        .merge(changes::router())
        .merge(comments::router())
        .merge(dependencies::router())
        .merge(notifications::router())
        .merge(open_tasks::router())
        .merge(progress::router())
        .merge(projects::router())
        .merge(search::router())
        .merge(sharing::router())
        .merge(status_updates::router())
        .merge(tasks::router())
        .merge(views::router())
        .merge(ordering::router())
}

// A browser tab can only narrow the identity established by the RSAuth guard.
pub async fn check_expected_owner(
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
