use axum::Extension;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, RawQuery, State, rejection::BytesRejection};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Sse};
use milestones_contracts::{ErrorResponse, ProviderChatRequest};
use milestones_core::DomainError;
use milestones_middleware::{Caller, HttpError, StreamVerifier};
use rsauth::AuthError;
use tokio::sync::watch;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::config::{AppState, normalize};
use crate::provider::chat::{events, prepare};
use crate::routes::providers::{parse, valid_model, validate};

pub(in crate::routes) fn router(
    verifier: StreamVerifier,
    shutdown: watch::Sender<bool>,
) -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(chat))
        .route_layer(DefaultBodyLimit::max(8 * 1024))
        .route_layer(Extension((verifier, shutdown)))
}

/// Send only the confirmed prompt to the saved model. No history or project data is attached.
/// The destination is the normalized compatible base or the official OpenAI v1 base.
/// Read text events with a JSON text field until done or error. Never replay automatically.
#[utoipa::path(
    post, path = "/api/v1/ai/providers/{provider}/chat", tag = "providers", operation_id = "chatAiProvider",
    params(("provider" = String, Path, description = "openai or openai-compatible")),
    security(("bearerAuth" = [])), request_body = ProviderChatRequest,
    responses(
        (status = 200, description = "Single turn with text, done or error events", body = String, content_type = "text/event-stream"),
        (status = 400, description = "Invalid prompt or consent", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Endpoint not allowed", body = ErrorResponse),
        (status = 404, description = "Provider not configured", body = ErrorResponse),
        (status = 409, description = "Saved settings differ from consent", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 422, description = "Key or model unavailable", body = ErrorResponse),
        (status = 429, description = "Too many provider requests", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse),
        (status = 503, description = "Saved key unavailable", body = ErrorResponse)
    )
)]
async fn chat(
    State(state): State<AppState>,
    Extension(runtime): Extension<(StreamVerifier, watch::Sender<bool>)>,
    caller: Caller,
    Path(provider): Path<String>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<impl IntoResponse, HttpError> {
    validate(query, &provider)?;
    let input: ProviderChatRequest = parse(&headers, body)?;
    if provider == "anthropic"
        || !input.send_prompt
        || !valid_model(&input.model)
        || normalize(&input.destination).as_deref() != Some(input.destination.as_str())
        || input.prompt.trim().is_empty()
        || input.prompt.len() > 4096
        || input
            .prompt
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
    {
        return Err(DomainError::validation(
            "Check the prompt and confirm the provider, model and destination.",
        )
        .into());
    }
    let (verifier, shutdown) = runtime;
    let session = verifier.session(caller, headers)?;
    let permit = state
        .provider_slots
        .try_acquire_owned()
        .map_err(|_| HttpError::Status {
            status: StatusCode::TOO_MANY_REQUESTS,
            code: "PROVIDER_BUSY",
            message: "Too many provider requests. Try again later.",
        })?;
    let saved = state
        .providers
        .connection(caller.user_id, &provider)
        .await?
        .ok_or_else(|| DomainError::not_found("Provider", &provider))?;
    // The guard ran before body extraction and the settings lookup. Check
    // again before opening the credential or starting the provider request.
    if !session.valid().await {
        return Err(AuthError::Unauthorized.into());
    }
    let turn = prepare(&state.config, caller.user_id, &provider, &saved, &input)?;
    Ok((
        [("x-accel-buffering", "no")],
        Sse::new(events(turn, permit, session, shutdown.subscribe())),
    ))
}
