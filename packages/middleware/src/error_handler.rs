//! Maps errors to HTTP responses.
//!
//! Services fail with `DomainError`; handlers return `Result<_, HttpError>` and `?` converts.
//! Every failure body is a `milestones_contracts::ErrorResponse`.
//!
//! | Error | Status |
//! | --- | --- |
//! | `Validation` | 400 |
//! | `Domain` | 400 |
//! | `Forbidden` | 403 |
//! | `EntityNotFound` | 404 |
//! | `BusinessRule` | 412 for stale revisions, 429 for too many invitations, 409 when a device is behind the encrypted account, otherwise 422 |
//! | `Internal` | 500 (generic message, operational key in logs) |

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use milestones_contracts::ErrorResponse;
use milestones_core::DomainError;
use milestones_core::domains::sealed::CONFLICTS;
use milestones_core::domains::sharing::limit::INVITE_LIMITED;

#[cfg(feature = "server")]
use crate::auth::AuthRejection;
#[cfg(feature = "server")]
use crate::request_id;

#[derive(Debug)]
pub enum HttpError {
    /// A domain or infrastructure failure from a service.
    Domain(DomainError),
    #[cfg(feature = "server")]
    Auth(AuthRejection),
    /// A transport-level rejection (for example an oversized body) with a fixed message.
    Status {
        status: StatusCode,
        message: &'static str,
        code: &'static str,
    },
}

impl From<DomainError> for HttpError {
    fn from(error: DomainError) -> Self {
        #[cfg(feature = "server")]
        if error.code() == "UNAUTHORIZED" {
            return rsauth::AuthError::Unauthorized.into();
        }
        Self::Domain(error)
    }
}

impl IntoResponse for HttpError {
    fn into_response(self) -> Response {
        let (status, body, domain) = match self {
            Self::Domain(error) => (status_code(&error), format_error(&error), Some(error)),
            Self::Status {
                status,
                message,
                code,
            } => (status, ErrorResponse::new(message, code), None),
            // Delegate the provider's status, headers, body and logging together.
            #[cfg(feature = "server")]
            Self::Auth(error) => {
                return error.with_request_id(request_id::current()).into_response();
            }
        };
        #[cfg(feature = "server")]
        let body = ErrorResponse {
            request_id: request_id::current(),
            ..body
        };
        log(domain.as_ref(), status, &body);
        (status, Json(body)).into_response()
    }
}

/// Fallback for unknown routes.
pub async fn not_found() -> Response {
    HttpError::Status {
        status: StatusCode::NOT_FOUND,
        message: "Not found",
        code: "NOT_FOUND",
    }
    .into_response()
}

/// Fallback for a known route called with a method it does not have.
pub async fn method_not_allowed() -> Response {
    HttpError::Status {
        status: StatusCode::METHOD_NOT_ALLOWED,
        message: "Method not allowed",
        code: "METHOD_NOT_ALLOWED",
    }
    .into_response()
}

pub fn status_code(error: &DomainError) -> StatusCode {
    match error {
        DomainError::Forbidden { .. } => StatusCode::FORBIDDEN,
        DomainError::EntityNotFound { .. } => StatusCode::NOT_FOUND,
        DomainError::Validation { .. } | DomainError::Domain { .. } => StatusCode::BAD_REQUEST,
        DomainError::BusinessRule { rule_code, .. } if rule_code == "REQUEST_TIMEOUT" => {
            StatusCode::REQUEST_TIMEOUT
        }
        DomainError::BusinessRule { rule_code, .. } if rule_code == "STALE_REVISION" => {
            StatusCode::PRECONDITION_FAILED
        }
        DomainError::BusinessRule { rule_code, .. }
            if matches!(
                rule_code.as_str(),
                INVITE_LIMITED | "UPLOAD_BUSY" | "BACKUP_LOOKUP_RATE_LIMITED"
            ) =>
        {
            StatusCode::TOO_MANY_REQUESTS
        }
        DomainError::BusinessRule { rule_code, .. } if CONFLICTS.contains(&rule_code.as_str()) => {
            StatusCode::CONFLICT
        }
        DomainError::BusinessRule { .. } => StatusCode::UNPROCESSABLE_ENTITY,
        DomainError::Internal { .. } => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

pub fn format_error(error: &DomainError) -> ErrorResponse {
    if matches!(error, DomainError::Internal { .. }) {
        return ErrorResponse::new("An unexpected error occurred", "INTERNAL_ERROR");
    }
    let field = match error {
        DomainError::Validation { field, .. } => field.clone(),
        _ => None,
    };
    let details = error.context();
    ErrorResponse {
        error: error.to_string(),
        code: Some(error.code().to_owned()),
        field,
        details: (!details.is_empty()).then_some(details),
        ..ErrorResponse::default()
    }
}

fn log(error: Option<&DomainError>, status: StatusCode, body: &ErrorResponse) {
    let status_code = status.as_u16();
    let code = body.code.as_deref();
    let request_id = body.request_id.as_deref();

    if status.is_server_error() {
        let reason = match error {
            Some(DomainError::Internal { key, .. }) => Some(key.as_str()),
            _ => None,
        };
        tracing::error!(
            status = status_code,
            code,
            reason,
            request_id,
            "middleware.error.internal"
        );
    } else {
        tracing::warn!(
            status = status_code,
            code,
            request_id,
            "middleware.error.client"
        );
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn json_body(error: &DomainError) -> Value {
        serde_json::to_value(format_error(error)).expect("serializes")
    }

    #[test]
    fn maps_validation_to_400() {
        let error = DomainError::validation("Invalid email").with_field("email");
        assert_eq!(status_code(&error), StatusCode::BAD_REQUEST);
        assert_eq!(
            json_body(&error),
            json!({ "error": "Invalid email", "code": "VALIDATION_ERROR", "field": "email" })
        );
    }

    #[test]
    fn includes_validation_offsets_in_details() {
        let error = DomainError::validation("Unknown status.")
            .with_field("filter")
            .with_context("start", 7)
            .with_context("end", 11);
        assert_eq!(json_body(&error)["details"], json!({"start": 7, "end": 11}));
    }

    #[test]
    fn maps_forbidden_to_403() {
        let error = DomainError::forbidden("Not allowed").with_context("scope", "project");
        assert_eq!(status_code(&error), StatusCode::FORBIDDEN);
        assert_eq!(
            json_body(&error),
            json!({ "error": "Not allowed", "code": "FORBIDDEN", "details": { "scope": "project" } })
        );
    }

    #[test]
    fn maps_not_found_to_404() {
        let error = DomainError::not_found("Widget", "abc");
        assert_eq!(status_code(&error), StatusCode::NOT_FOUND);
        assert_eq!(
            json_body(&error),
            json!({
                "error": "Widget with id 'abc' not found",
                "code": "ENTITY_NOT_FOUND",
                "details": { "entityName": "Widget", "entityId": "abc" }
            })
        );
    }

    #[test]
    fn maps_business_rule_to_422() {
        let error = DomainError::business_rule("Rule violated", "RULE_VIOLATED");
        assert_eq!(status_code(&error), StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(
            json_body(&error),
            json!({ "error": "Rule violated", "code": "RULE_VIOLATED" })
        );
    }

    #[test]
    fn maps_domain_to_400() {
        let error = DomainError::new("Domain failure", "CUSTOM");
        assert_eq!(status_code(&error), StatusCode::BAD_REQUEST);
        assert_eq!(json_body(&error)["code"], "CUSTOM");
    }

    #[test]
    fn hides_internal_errors() {
        let error = DomainError::internal("database.widgets.insert.failed", "boom");
        assert_eq!(status_code(&error), StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(
            json_body(&error),
            json!({ "error": "An unexpected error occurred", "code": "INTERNAL_ERROR" })
        );
    }
}
