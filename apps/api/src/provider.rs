//! Opt-in provider transport for a single confirmed chat turn.
pub(crate) mod chat;
mod transport;

use axum::http::StatusCode;
use milestones_middleware::HttpError;

#[derive(Debug, PartialEq, Eq)]
enum Failure {
    Denied,
    Key,
    Model,
    Endpoint,
    Timeout,
}

impl Failure {
    fn rejection_code(&self) -> Option<&'static str> {
        match self {
            Self::Key => Some("PROVIDER_KEY_REJECTED"),
            Self::Model => Some("PROVIDER_MODEL_UNAVAILABLE"),
            _ => None,
        }
    }
}

impl From<Failure> for HttpError {
    fn from(error: Failure) -> Self {
        let (status, code, message) = match error {
            Failure::Denied => (
                StatusCode::FORBIDDEN,
                "PROVIDER_ENDPOINT_DENIED",
                "This endpoint is not allowed. Ask the server administrator to enable it. API keys require HTTPS.",
            ),
            Failure::Key => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "PROVIDER_KEY_REJECTED",
                "Check the provider API key and its permissions.",
            ),
            Failure::Model => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "PROVIDER_MODEL_UNAVAILABLE",
                "Check the model name and your access to it.",
            ),
            Failure::Endpoint => (
                StatusCode::BAD_GATEWAY,
                "PROVIDER_UNAVAILABLE",
                "The provider did not respond as expected. Check the base URL and server availability.",
            ),
            Failure::Timeout => (
                StatusCode::GATEWAY_TIMEOUT,
                "PROVIDER_TIMEOUT",
                "The provider connection timed out.",
            ),
        };
        Self::Status {
            status,
            code,
            message,
        }
    }
}
