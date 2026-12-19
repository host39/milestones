use axum::Extension;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, RawQuery, State, rejection::BytesRejection};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response, Sse};
use milestones_contracts::{ErrorResponse, ProviderChatRequest, ProviderProjectChatRequest};
use milestones_core::DomainError;
use milestones_middleware::{Caller, HttpError, StreamVerifier};
use rsauth::AuthError;
use tokio::sync::watch;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::config::{AppState, normalize, valid_model};
use crate::provider::chat::{events, prepare, validate_selection};
use crate::routes::input::ResourceId;
use crate::routes::providers::project::snapshot;
use crate::routes::providers::{parse, validate};

pub(in crate::routes) fn router(
    verifier: StreamVerifier,
    shutdown: watch::Sender<bool>,
) -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(chat))
        .routes(routes!(project_chat))
        .route_layer(DefaultBodyLimit::max(8 * 1024))
        .route_layer(Extension((verifier, shutdown)))
}

/// Send only the confirmed prompt to the configured model. No history or project data is attached.
/// The destination is the normalized compatible base or the official OpenAI v1 base.
/// Read text events with a JSON text field until done or error. Never replay automatically.
#[utoipa::path(
    post, path = "/api/v1/ai/chat", tag = "providers", operation_id = "chatAiProvider",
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
        (status = 429, description = "Too many provider requests", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn chat(
    State(state): State<AppState>,
    Extension(runtime): Extension<(StreamVerifier, watch::Sender<bool>)>,
    caller: Caller,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<impl IntoResponse, HttpError> {
    validate(query)?;
    let input: ProviderChatRequest = parse(&headers, body)?;
    send(state, runtime, caller, headers, input, None).await
}

/// Send one confirmed prompt and a bounded, owner-scoped summary of the project.
/// The snapshot contains the project title and status, progress counts and at most ten task titles and statuses.
#[utoipa::path(
    post, path = "/api/v1/ai/projects/{projectId}/chat", tag = "providers", operation_id = "chatAboutProject",
    security(("bearerAuth" = [])), params(("projectId" = String, Path, format = "uuid")),
    request_body = ProviderProjectChatRequest,
    responses(
        (status = 200, description = "Single turn with text, done or error events", body = String, content_type = "text/event-stream"),
        (status = 400, description = "Invalid prompt, project ID or consent", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval or provider endpoint not allowed", body = ErrorResponse),
        (status = 404, description = "Project or provider not available", body = ErrorResponse),
        (status = 409, description = "Configured provider differs from consent", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 429, description = "Too many provider requests", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn project_chat(
    State(state): State<AppState>,
    Extension(runtime): Extension<(StreamVerifier, watch::Sender<bool>)>,
    caller: Caller,
    ResourceId(project): ResourceId,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, HttpError> {
    validate(query)?;
    let input: ProviderProjectChatRequest = parse(&headers, body)?;
    if !input.send_project_data {
        return Err(DomainError::validation("Confirm sharing data from this project.").into());
    }
    send(state, runtime, caller, headers, input.turn, Some(project)).await
}

async fn send(
    state: AppState,
    runtime: (StreamVerifier, watch::Sender<bool>),
    caller: Caller,
    headers: HeaderMap,
    input: ProviderChatRequest,
    project: Option<Uuid>,
) -> Result<Response, HttpError> {
    if !input.send_prompt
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
    let settings = state
        .config
        .provider
        .as_ref()
        .ok_or_else(|| DomainError::not_found("Provider", "assistant"))?;
    validate_selection(settings, &input)?;
    let (verifier, shutdown) = runtime;
    let session = verifier.session(caller, headers)?;
    if !session.valid().await {
        return Err(AuthError::Unauthorized.into());
    }
    let permit = state
        .provider_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| HttpError::Status {
            status: StatusCode::TOO_MANY_REQUESTS,
            code: "PROVIDER_BUSY",
            message: "Too many provider requests. Try again later.",
        })?;
    let project_data = if let Some(project) = project {
        let snapshot = snapshot(&state, caller.user_id, project).await?;
        if !session.valid().await {
            return Err(AuthError::Unauthorized.into());
        }
        Some(snapshot)
    } else {
        None
    };
    let turn = prepare(settings, &input, project_data)?;
    Ok((
        [("x-accel-buffering", "no")],
        Sse::new(events(turn, permit, session, shutdown.subscribe())),
    )
        .into_response())
}
