//! The assistant's saved answers and what it may read. The request to the provider is the server's.

mod context;
mod history;
mod preferences;

use axum::body::Bytes;
use axum::extract::rejection::BytesRejection;
use axum::http::{HeaderMap, StatusCode, header::CONTENT_TYPE};
use milestones_core::DomainError;
use milestones_middleware::{HttpError, JsonBody};
use utoipa_axum::router::OpenApiRouter;

use crate::Planning;
pub use crate::assistant::context::{Subject, context};

pub(crate) fn router() -> OpenApiRouter<Planning> {
    preferences::router().merge(history::router())
}

fn invalid() -> HttpError {
    DomainError::validation("The assistant request is invalid.").into()
}

pub fn validate(query: Option<String>) -> Result<(), HttpError> {
    if query.is_some_and(|value| !value.is_empty()) {
        return Err(invalid());
    }
    Ok(())
}

// Avoid attaching serde's detailed errors (potentially including user input) to rejection traces.
pub fn parse<T: serde::de::DeserializeOwned>(
    headers: &HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<T, HttpError> {
    let json = headers
        .get(CONTENT_TYPE)
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.split(';').next())
        .is_some_and(|h| h.trim().eq_ignore_ascii_case("application/json"));
    if !json {
        return Err(HttpError::Status {
            status: StatusCode::UNSUPPORTED_MEDIA_TYPE,
            code: "UNSUPPORTED_MEDIA_TYPE",
            message: "Request body must be JSON.",
        });
    }
    let body = body.map_err(|err| {
        if err.status() == StatusCode::PAYLOAD_TOO_LARGE {
            HttpError::Status {
                status: err.status(),
                code: "PAYLOAD_TOO_LARGE",
                message: "Request body is too large.",
            }
        } else {
            invalid()
        }
    })?;
    serde_json::from_slice::<JsonBody<T>>(&body)
        .map(|body| body.0)
        .map_err(|_| invalid())
}
