pub(super) mod chat;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State, rejection::BytesRejection};
use axum::http::{HeaderMap, StatusCode, header::CONTENT_TYPE};
use milestones_contracts::{
    DetailsResponse, ErrorResponse, ListResponse, ProviderDto, PutProviderRequest,
};
use milestones_core::DomainError;
use milestones_database::repositories::ProviderMetadata;
use milestones_middleware::{Caller, HttpError, JsonBody};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use zeroize::Zeroizing;

use crate::config::{AppState, normalize};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list))
        .routes(routes!(replace, remove))
        .routes(routes!(test_connection))
}

fn metadata(row: ProviderMetadata) -> ProviderDto {
    ProviderDto {
        provider: row.provider,
        model: row.model,
        base_url: row.base_url,
        has_api_key: row.has_api_key,
    }
}

fn invalid() -> HttpError {
    DomainError::validation("Check the provider, model, endpoint and API key.").into()
}

fn validate(query: Option<String>, provider: &str) -> Result<(), HttpError> {
    if query.is_some_and(|value| !value.is_empty())
        || !matches!(provider, "openai" | "anthropic" | "openai-compatible")
    {
        return Err(invalid());
    }
    Ok(())
}

fn valid_model(model: &str) -> bool {
    (1..=128).contains(&model.len())
        && model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:/-".contains(&b))
}

fn endpoint(provider: &str, value: Option<&str>) -> Result<Option<String>, HttpError> {
    if provider != "openai-compatible" {
        return if value.is_none() {
            Ok(None)
        } else {
            Err(invalid())
        };
    }
    value.and_then(normalize).map(Some).ok_or_else(invalid)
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

/// List only the current caller's provider metadata.
#[utoipa::path(
    get, path = "/api/v1/ai/providers", tag = "providers", operation_id = "listAiProviders",
    security(("bearerAuth" = [])),
    responses(
        (status = 200, description = "Configured providers", body = ListResponse<ProviderDto>),
        (status = 400, description = "Unexpected query", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn list(
    State(state): State<AppState>,
    caller: Caller,
    RawQuery(query): RawQuery,
) -> Result<Json<ListResponse<ProviderDto>>, HttpError> {
    if query.is_some_and(|value| !value.is_empty()) {
        return Err(invalid());
    }
    let rows = state.providers.list(caller.user_id).await?;
    Ok(Json(ListResponse {
        total: rows.len() as u64,
        items: rows.into_iter().map(metadata).collect(),
    }))
}

/// Replace settings and the credential together. A null key clears the credential.
/// The server only stores configuration. It does not contact the endpoint.
#[utoipa::path(
    put, path = "/api/v1/ai/providers/{provider}", tag = "providers", operation_id = "putAiProvider",
    params(("provider" = String, Path, description = "openai, anthropic or openai-compatible")),
    security(("bearerAuth" = [])), request_body = PutProviderRequest,
    responses(
        (status = 200, description = "Updated metadata", body = DetailsResponse<ProviderDto>),
        (status = 400, description = "Invalid configuration", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse),
        (status = 503, description = "Provider key storage unavailable", body = ErrorResponse)
    )
)]
async fn replace(
    State(state): State<AppState>,
    caller: Caller,
    Path(provider): Path<String>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Json<DetailsResponse<ProviderDto>>, HttpError> {
    validate(query, &provider)?;
    let request: PutProviderRequest = parse(&headers, body)?;
    let key = request.api_key.map(Zeroizing::new);
    let model = request.model.trim();
    if !valid_model(model) {
        return Err(invalid());
    }
    let base = endpoint(&provider, request.base_url.as_deref())?;
    let sealed = if let Some(key) = key {
        if !(1..=2048).contains(&key.len()) || !key.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(invalid());
        }
        let server_key = state
            .config
            .provider_key
            .as_ref()
            .ok_or(HttpError::Status {
                status: StatusCode::SERVICE_UNAVAILABLE,
                code: "PROVIDER_KEYS_UNAVAILABLE",
                message: "Provider key storage is not configured.",
            })?;
        Some(server_key.seal(caller.user_id, &provider, model, base.as_deref(), &key)?)
    } else {
        None
    };
    let row = state
        .providers
        .replace(
            caller.user_id,
            &provider,
            model,
            base.as_deref(),
            sealed.as_deref(),
        )
        .await?;
    Ok(Json(DetailsResponse {
        data: metadata(row),
    }))
}

/// Remove this caller's provider and any associated key.
#[utoipa::path(
    delete, path = "/api/v1/ai/providers/{provider}", tag = "providers", operation_id = "deleteAiProvider",
    params(("provider" = String, Path, description = "openai, anthropic or openai-compatible")),
    security(("bearerAuth" = [])),
    responses(
        (status = 204, description = "Provider absent"),
        (status = 400, description = "Invalid provider", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn remove(
    State(state): State<AppState>,
    caller: Caller,
    Path(provider): Path<String>,
    RawQuery(query): RawQuery,
) -> Result<StatusCode, HttpError> {
    validate(query, &provider)?;
    state.providers.remove(caller.user_id, &provider).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Check model availability with the caller's saved settings. No prompt is sent.
#[utoipa::path(
    post, path = "/api/v1/ai/providers/{provider}/test", tag = "providers", operation_id = "testAiProvider",
    params(("provider" = String, Path, description = "openai, anthropic or openai-compatible")),
    security(("bearerAuth" = [])),
    responses(
        (status = 204, description = "Model available"),
        (status = 400, description = "Invalid provider, body or query", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Endpoint not allowed", body = ErrorResponse),
        (status = 404, description = "Provider not configured", body = ErrorResponse),
        (status = 422, description = "Key or model unavailable", body = ErrorResponse),
        (status = 429, description = "Too many tests", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse),
        (status = 502, description = "Invalid response or unreachable endpoint", body = ErrorResponse),
        (status = 503, description = "Saved key unavailable", body = ErrorResponse),
        (status = 504, description = "Provider timed out", body = ErrorResponse)
    )
)]
async fn test_connection(
    State(state): State<AppState>,
    caller: Caller,
    Path(provider): Path<String>,
    RawQuery(query): RawQuery,
    body: Result<Bytes, BytesRejection>,
) -> Result<StatusCode, HttpError> {
    validate(query, &provider)?;
    if !body.is_ok_and(|body| body.is_empty()) {
        return Err(invalid());
    }
    let _slot = state
        .provider_slots
        .try_acquire()
        .map_err(|_| HttpError::Status {
            status: StatusCode::TOO_MANY_REQUESTS,
            code: "PROVIDER_TEST_BUSY",
            message: "Too many connection tests. Try again later.",
        })?;
    let saved = state
        .providers
        .connection(caller.user_id, &provider)
        .await?
        .ok_or_else(|| DomainError::not_found("Provider", &provider))?;
    crate::provider::probe(&state.config, caller.user_id, &provider, saved).await?;
    Ok(StatusCode::NO_CONTENT)
}
