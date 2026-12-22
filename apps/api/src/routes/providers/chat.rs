use axum::Extension;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, RawQuery, State, rejection::BytesRejection};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response, Sse};
use milestones_contracts::{
    ErrorResponse, ProviderChatRequest, ProviderContextChatRequest, ProviderContextDto,
    ProviderGoalChatRequest, ProviderProjectChatRequest, ProviderTaskChatRequest,
    ProviderViewChatRequest,
};
use milestones_core::DomainError;
use milestones_middleware::{Caller, HttpError, StreamVerifier};
use milestones_planning::assistant::{self, Subject, parse, validate};
use milestones_planning::input::{ResourceId, SubtaskIds, TaskIds, ViewIds};
use rsauth::AuthError;
use tokio::sync::watch;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::config::{AppState, normalize, valid_model};
use crate::provider::chat::{events, prepare, validate_selection};

/// The prompt and the longest summary, which has the titles of a project and ten tasks.
const MAX_CONTEXT_BODY: usize = 32 * 1024;

pub(in crate::routes) fn router(
    verifier: StreamVerifier,
    shutdown: watch::Sender<bool>,
) -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(chat))
        .routes(routes!(project_chat))
        .routes(routes!(goal_chat))
        .routes(routes!(task_chat))
        .routes(routes!(subtask_chat))
        .routes(routes!(view_chat))
        .route_layer(DefaultBodyLimit::max(8 * 1024))
        .merge(
            OpenApiRouter::new()
                .routes(routes!(context_chat))
                .route_layer(DefaultBodyLimit::max(MAX_CONTEXT_BODY)),
        )
        .route_layer(Extension((verifier, shutdown)))
}

/// Send only the confirmed prompt to the configured model. No history or project data is attached.
/// The destination is the configured provider's exact normalized API base.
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
    send(state, runtime, caller, headers, input, Context::None).await
}

/// Send one confirmed prompt and the summary that the device of an encrypted account made.
/// The server stores neither of them.
#[utoipa::path(
    post, path = "/api/v1/ai/context/chat", tag = "providers", operation_id = "chatWithContext",
    security(("bearerAuth" = [])), request_body = ProviderContextChatRequest,
    responses(
        (status = 200, description = "Single turn with text, done or error events", body = String, content_type = "text/event-stream"),
        (status = 400, description = "Invalid prompt, summary or consent", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval or provider endpoint not allowed", body = ErrorResponse),
        (status = 404, description = "Provider not available", body = ErrorResponse),
        (status = 409, description = "Configured provider differs from consent", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 429, description = "Too many provider requests", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn context_chat(
    State(state): State<AppState>,
    Extension(runtime): Extension<(StreamVerifier, watch::Sender<bool>)>,
    caller: Caller,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, HttpError> {
    validate(query)?;
    let input: ProviderContextChatRequest = parse(&headers, body)?;
    if !input.send_context || !input.context.data.is_object() {
        return Err(DomainError::validation("Confirm sharing the summary.").into());
    }
    send(
        state,
        runtime,
        caller,
        headers,
        input.turn,
        Context::Given(input.context),
    )
    .await
}

/// Send one confirmed prompt and a bounded, owner-scoped summary of the project.
/// The snapshot contains the project title and status, progress counts and at most ten task titles and statuses.
/// Active projects also include the count of overdue open top-level tasks.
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
        (status = 422, description = "Project is excluded from Ask AI", body = ErrorResponse),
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
    send(
        state,
        runtime,
        caller,
        headers,
        input.turn,
        Context::About(Subject::Project(project)),
    )
    .await
}

/// Send one confirmed prompt and a bounded, owner-scoped summary of the goal.
/// The snapshot contains the goal title and counts of live unarchived projects by status.
#[utoipa::path(
    post, path = "/api/v1/ai/goals/{goalId}/chat", tag = "providers", operation_id = "chatAboutGoal",
    security(("bearerAuth" = [])), params(("goalId" = String, Path, format = "uuid")),
    request_body = ProviderGoalChatRequest,
    responses(
        (status = 200, description = "Single turn with text, done or error events", body = String, content_type = "text/event-stream"),
        (status = 400, description = "Invalid prompt, goal ID or consent", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval or provider endpoint not allowed", body = ErrorResponse),
        (status = 404, description = "Goal or provider not available", body = ErrorResponse),
        (status = 409, description = "Configured provider differs from consent", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 429, description = "Too many provider requests", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn goal_chat(
    State(state): State<AppState>,
    Extension(runtime): Extension<(StreamVerifier, watch::Sender<bool>)>,
    caller: Caller,
    ResourceId(goal): ResourceId,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, HttpError> {
    validate(query)?;
    let input: ProviderGoalChatRequest = parse(&headers, body)?;
    if !input.send_goal_data {
        return Err(DomainError::validation("Confirm sharing data from this goal.").into());
    }
    send(
        state,
        runtime,
        caller,
        headers,
        input.turn,
        Context::About(Subject::Goal(goal)),
    )
    .await
}

/// Send a confirmed prompt with the current task title, status and planning dates.
#[utoipa::path(
    post, path = "/api/v1/ai/projects/{projectId}/tasks/{taskId}/chat", tag = "providers", operation_id = "chatAboutTask",
    params(("projectId" = String, Path, format = "uuid"), ("taskId" = String, Path, format = "uuid")),
    security(("bearerAuth" = [])), request_body = ProviderTaskChatRequest,
    responses(
        (status = 200, description = "Single turn with text, done or error events", body = String, content_type = "text/event-stream"),
        (status = 400, description = "Invalid prompt, IDs or consent", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval or provider endpoint not allowed", body = ErrorResponse),
        (status = 404, description = "Work item or provider not available", body = ErrorResponse),
        (status = 409, description = "Configured provider differs from consent", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 422, description = "Project is excluded from Ask AI", body = ErrorResponse),
        (status = 429, description = "Too many provider requests", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn task_chat(
    State(state): State<AppState>,
    Extension(runtime): Extension<(StreamVerifier, watch::Sender<bool>)>,
    caller: Caller,
    ids: TaskIds,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, HttpError> {
    validate(query)?;
    let input = task_consent(&headers, body)?;
    send(
        state,
        runtime,
        caller,
        headers,
        input.turn,
        Context::About(Subject::Task(ids.scope())),
    )
    .await
}

/// Send a confirmed prompt with the current subtask title, status and planning dates.
#[utoipa::path(
    post, path = "/api/v1/ai/projects/{projectId}/tasks/{taskId}/subtasks/{subtaskId}/chat", tag = "providers", operation_id = "chatAboutSubtask",
    params(("projectId" = String, Path, format = "uuid"), ("taskId" = String, Path, format = "uuid"), ("subtaskId" = String, Path, format = "uuid")),
    security(("bearerAuth" = [])), request_body = ProviderTaskChatRequest,
    responses(
        (status = 200, description = "Single turn with text, done or error events", body = String, content_type = "text/event-stream"),
        (status = 400, description = "Invalid prompt, IDs or consent", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval or provider endpoint not allowed", body = ErrorResponse),
        (status = 404, description = "Work item or provider not available", body = ErrorResponse),
        (status = 409, description = "Configured provider differs from consent", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 422, description = "Project is excluded from Ask AI", body = ErrorResponse),
        (status = 429, description = "Too many provider requests", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn subtask_chat(
    State(state): State<AppState>,
    Extension(runtime): Extension<(StreamVerifier, watch::Sender<bool>)>,
    caller: Caller,
    ids: SubtaskIds,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, HttpError> {
    validate(query)?;
    let input = task_consent(&headers, body)?;
    send(
        state,
        runtime,
        caller,
        headers,
        input.turn,
        Context::About(Subject::Task(ids.scope())),
    )
    .await
}

fn task_consent(
    headers: &HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<ProviderTaskChatRequest, HttpError> {
    let input: ProviderTaskChatRequest = parse(headers, body)?;
    if !input.send_task_data {
        return Err(DomainError::validation("Confirm sharing data from this task.").into());
    }
    Ok(input)
}

/// Send a confirmed prompt with the current view title, layout and saved filter.
#[utoipa::path(
    post, path = "/api/v1/ai/projects/{projectId}/views/{viewId}/chat", tag = "providers", operation_id = "chatAboutView",
    params(("projectId" = String, Path, format = "uuid"), ("viewId" = String, Path, format = "uuid")),
    security(("bearerAuth" = [])), request_body = ProviderViewChatRequest,
    responses(
        (status = 200, description = "Single turn with text, done or error events", body = String, content_type = "text/event-stream"),
        (status = 400, description = "Invalid prompt, IDs or consent", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval or provider endpoint not allowed", body = ErrorResponse),
        (status = 404, description = "View or provider not available", body = ErrorResponse),
        (status = 409, description = "Configured provider differs from consent", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 422, description = "Project is excluded from Ask AI", body = ErrorResponse),
        (status = 429, description = "Too many provider requests", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn view_chat(
    State(state): State<AppState>,
    Extension(runtime): Extension<(StreamVerifier, watch::Sender<bool>)>,
    caller: Caller,
    ids: ViewIds,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, HttpError> {
    validate(query)?;
    let input: ProviderViewChatRequest = parse(&headers, body)?;
    if !input.send_view_data {
        return Err(DomainError::validation("Confirm sharing data from this view.").into());
    }
    send(
        state,
        runtime,
        caller,
        headers,
        input.turn,
        Context::About(Subject::View {
            project: ids.project_id,
            view: ids.view_id,
        }),
    )
    .await
}

/// What goes to the provider with the prompt.
enum Context {
    None,
    /// The server makes the summary.
    About(Subject),
    /// The device of an encrypted account made it.
    Given(ProviderContextDto),
}

async fn send(
    state: AppState,
    runtime: (StreamVerifier, watch::Sender<bool>),
    caller: Caller,
    headers: HeaderMap,
    input: ProviderChatRequest,
    context: Context,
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
    let context = match context {
        Context::None => None,
        Context::About(subject) => {
            Some(assistant::context(&state.planning, caller.user_id, subject).await?)
        }
        Context::Given(context) => Some(context),
    };
    if context.is_some() && !session.valid().await {
        return Err(AuthError::Unauthorized.into());
    }
    let turn = prepare(settings, &input, context)?;
    Ok((
        [("x-accel-buffering", "no")],
        Sse::new(events(turn, permit, session, shutdown.subscribe())),
    )
        .into_response())
}
