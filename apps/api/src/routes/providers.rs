pub(super) mod chat;
mod history;
mod preferences;
mod snapshot;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{RawQuery, State, rejection::BytesRejection};
use axum::http::{HeaderMap, StatusCode, header::CONTENT_TYPE};
use milestones_contracts::{DetailsResponse, ErrorResponse, ProviderDto};
use milestones_core::DomainError;
use milestones_middleware::{HttpError, JsonBody};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::config::AppState;

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(settings))
        .merge(preferences::router())
        .merge(history::router())
}

fn invalid() -> HttpError {
    DomainError::validation("The assistant request is invalid.").into()
}

fn validate(query: Option<String>) -> Result<(), HttpError> {
    if query.is_some_and(|value| !value.is_empty()) {
        return Err(invalid());
    }
    Ok(())
}

// Avoid attaching serde's detailed errors (potentially including user input) to rejection traces.
fn parse<T: serde::de::DeserializeOwned>(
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

/// Public metadata for the operator-configured provider, or null when disabled.
#[utoipa::path(
    get, path = "/api/v1/ai/provider", tag = "providers", operation_id = "getAiProvider",
    security(("bearerAuth" = [])),
    responses(
        (status = 200, description = "Provider metadata when enabled", body = DetailsResponse<Option<ProviderDto>>),
        (status = 400, description = "Unexpected query", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String)))
    )
)]
async fn settings(
    State(state): State<AppState>,
    RawQuery(query): RawQuery,
) -> Result<Json<DetailsResponse<Option<ProviderDto>>>, HttpError> {
    validate(query)?;
    Ok(Json(DetailsResponse {
        data: state.config.provider.as_ref().map(|settings| ProviderDto {
            provider: settings.provider.to_owned(),
            model: settings.model.clone(),
            destination: settings.destination.clone(),
        }),
    }))
}
