use axum::Json;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{StatusCode, header::ETAG};
use axum::response::IntoResponse;
use milestones_contracts::{AppLinkDto, ErrorResponse, LinkAppDto};
use milestones_core::{AppLink, LinkApp, LinkChange, WorkScope, domains::taskies::TimeEntry};
use milestones_middleware::{Caller, HttpError, JsonBody};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::config::AppState;
use crate::routes::input::{IfMatch, SubtaskIds, TaskIds};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_task, add_task))
        .routes(routes!(unlink_task))
        .routes(routes!(time_task))
        .routes(routes!(list_subtask, add_subtask))
        .routes(routes!(unlink_subtask))
        .routes(routes!(time_subtask))
        .route_layer(DefaultBodyLimit::max(16 * 1024))
        .route_layer(axum::middleware::from_fn(
            crate::routes::check_expected_owner,
        ))
}

fn dto(link: &AppLink) -> AppLinkDto {
    AppLinkDto {
        app: match link.app() {
            LinkApp::Taskies => LinkAppDto::Taskies,
            LinkApp::Habits => LinkAppDto::Habits,
            LinkApp::Milestones => LinkAppDto::Milestones,
        },
        server: link.server().to_owned(),
        id: link.id().to_owned(),
    }
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct Recurrence {
    server: String,
    id: String,
    next_occurrence: Option<String>,
    last_completed_at: Option<i64>,
    total: u32,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct TaskiesChange {
    server: String,
    id: String,
    #[schema(format = DateTime)]
    accepted_at: String,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct TaskiesTimeLink {
    server: String,
    id: String,
    entry_count: i32,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct TaskiesTimeTarget {
    server: String,
    id: String,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct TaskiesTimeEntry {
    id: String,
    started_at: i64,
    #[serde(deserialize_with = "present_time")]
    ended_at: Option<i64>,
    #[serde(deserialize_with = "present_time")]
    paused_at: Option<i64>,
    paused_ms: i64,
    note: String,
    created_at: i64,
    updated_at: i64,
}

fn present_time<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<i64>, D::Error> {
    Option::deserialize(input)
}

impl From<TaskiesTimeEntry> for TimeEntry {
    fn from(entry: TaskiesTimeEntry) -> Self {
        Self {
            id: entry.id,
            started_at: entry.started_at,
            ended_at: entry.ended_at,
            paused_at: entry.paused_at,
            paused_ms: entry.paused_ms,
            note: entry.note,
            created_at: entry.created_at,
            updated_at: entry.updated_at,
        }
    }
}

impl From<TimeEntry> for TaskiesTimeEntry {
    fn from(entry: TimeEntry) -> Self {
        Self {
            id: entry.id,
            started_at: entry.started_at,
            ended_at: entry.ended_at,
            paused_at: entry.paused_at,
            paused_ms: entry.paused_ms,
            note: entry.note,
            created_at: entry.created_at,
            updated_at: entry.updated_at,
        }
    }
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct ImportedTimeEntry {
    #[serde(flatten)]
    entry: TaskiesTimeEntry,
    elapsed_ms: Option<i64>,
}

#[derive(Serialize, ToSchema)]
struct TaskiesTimeDetails {
    entries: Vec<ImportedTimeEntry>,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct LinkList {
    items: Vec<AppLinkDto>,
    total: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    taskies_recurrence: Vec<Recurrence>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    taskies_last_changes: Vec<TaskiesChange>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    taskies_time: Vec<TaskiesTimeLink>,
}

async fn list(
    state: AppState,
    caller: Caller,
    scope: WorkScope,
) -> Result<impl IntoResponse, HttpError> {
    let (revision, links) = state.work.links(caller.user_id, scope).await?;
    let items = links.as_slice().iter().map(dto).collect::<Vec<_>>();
    let taskies_last_changes = state
        .taskies
        .last_changes(caller.user_id, scope.item_id, revision)
        .await?
        .into_iter()
        .map(|(server, id, accepted_at)| TaskiesChange {
            server,
            id,
            accepted_at: accepted_at.to_string(),
        })
        .collect();
    let taskies_time = state
        .taskies
        .time_links(caller.user_id, scope.item_id)
        .await?
        .into_iter()
        .filter(|(server, id, _)| {
            links.as_slice().iter().any(|link| {
                link.app() == LinkApp::Taskies && link.server() == server && link.id() == id
            })
        })
        .map(|(server, id, entry_count)| TaskiesTimeLink {
            server,
            id,
            entry_count,
        })
        .collect();
    let taskies_recurrence = state
        .taskies
        .recurrence_summaries(caller.user_id, scope.item_id)
        .await?
        .into_iter()
        .filter(|(server, id, _)| {
            links.as_slice().iter().any(|link| {
                link.app() == LinkApp::Taskies && link.server() == server && link.id() == id
            })
        })
        .map(|(server, id, summary)| Recurrence {
            server,
            id,
            next_occurrence: summary.next_occurrence.map(|date| date.to_string()),
            last_completed_at: summary.last_completed_at,
            total: summary.total,
        })
        .collect();
    Ok((
        [(ETAG, format!("\"{revision}\""))],
        Json(LinkList {
            total: items.len(),
            items,
            taskies_recurrence,
            taskies_last_changes,
            taskies_time,
        }),
    ))
}

async fn time_details(
    state: AppState,
    caller: Caller,
    scope: WorkScope,
    target: TaskiesTimeTarget,
) -> Result<Json<TaskiesTimeDetails>, HttpError> {
    let reference = AppLink::new(LinkApp::Taskies, target.server, target.id)?;
    let (_, links) = state.work.links(caller.user_id, scope).await?;
    if !links.as_slice().contains(&reference) {
        return Err(milestones_core::DomainError::not_found(
            "Taskies time",
            scope.item_id.to_string(),
        )
        .into());
    }
    let entries = state
        .taskies
        .time_entries(caller.user_id, scope.item_id, &reference)
        .await?
        .into_iter()
        .map(|entry| ImportedTimeEntry {
            elapsed_ms: entry.elapsed_ms(),
            entry: entry.into(),
        })
        .collect();
    Ok(Json(TaskiesTimeDetails { entries }))
}

#[utoipa::path(
    post, path = "/api/v1/projects/{projectId}/tasks/{taskId}/links/taskies-time", tag = "links",
    operation_id = "readTaskTaskiesTime",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"), ("taskId" = String, Path, format = "uuid")),
    request_body = TaskiesTimeTarget,
    responses(
        (status = 200, description = "Imported Taskies time entries", body = TaskiesTimeDetails),
        (status = 400, description = "Invalid selected link", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 404, description = "Imported entries unavailable", body = ErrorResponse),
    )
)]
async fn time_task(
    State(state): State<AppState>,
    caller: Caller,
    ids: TaskIds,
    JsonBody(target): JsonBody<TaskiesTimeTarget>,
) -> Result<impl IntoResponse, HttpError> {
    time_details(state, caller, ids.scope(), target).await
}

#[utoipa::path(
    post, path = "/api/v1/projects/{projectId}/tasks/{taskId}/subtasks/{subtaskId}/links/taskies-time", tag = "links",
    operation_id = "readSubtaskTaskiesTime",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"), ("taskId" = String, Path, format = "uuid"), ("subtaskId" = String, Path, format = "uuid")),
    request_body = TaskiesTimeTarget,
    responses(
        (status = 200, description = "Imported Taskies time entries", body = TaskiesTimeDetails),
        (status = 400, description = "Invalid selected link", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 404, description = "Imported entries unavailable", body = ErrorResponse),
    )
)]
async fn time_subtask(
    State(state): State<AppState>,
    caller: Caller,
    ids: SubtaskIds,
    JsonBody(target): JsonBody<TaskiesTimeTarget>,
) -> Result<impl IntoResponse, HttpError> {
    time_details(state, caller, ids.scope(), target).await
}

// Both actions carry the exact triple in JSON to keep peer identifiers out of URLs.
async fn change(
    state: AppState,
    caller: Caller,
    scope: WorkScope,
    condition: IfMatch,
    input: AppLinkDto,
    action: fn(AppLink) -> LinkChange,
) -> Result<impl IntoResponse, HttpError> {
    let app = match input.app {
        LinkAppDto::Taskies => LinkApp::Taskies,
        LinkAppDto::Habits => LinkApp::Habits,
        LinkAppDto::Milestones => LinkApp::Milestones,
    };
    let link = AppLink::new(app, input.server, input.id)?;
    let edit = condition.edit(caller.user_id, scope.item_id);
    let revision = state
        .work
        .change_link(scope.parent, edit, action(link))
        .await?;
    Ok((StatusCode::NO_CONTENT, [(ETAG, format!("\"{revision}\""))]))
}

#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}/tasks/{taskId}/links", tag = "links",
    operation_id = "listTaskAppLinks",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("taskId" = String, Path, format = "uuid")
    ),
    responses(
        (status = 200, description = "Task references and recurrence summaries with the current revision", body = LinkList, headers(("ETag" = String))),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Work item not found", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn list_task(
    State(state): State<AppState>,
    caller: Caller,
    ids: TaskIds,
) -> Result<impl IntoResponse, HttpError> {
    list(state, caller, ids.scope()).await
}

#[utoipa::path(
    post, path = "/api/v1/projects/{projectId}/tasks/{taskId}/links", tag = "links",
    operation_id = "addTaskAppLink",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("taskId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "Current task ETag")
    ),
    request_body = AppLinkDto,
    responses(
        (status = 204, description = "Reference appended, returns the current task revision", headers(("ETag" = String))),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Work item not found", body = ErrorResponse),
        (status = 412, description = "Stale work revision", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 428, description = "If-Match required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn add_task(
    State(state): State<AppState>,
    caller: Caller,
    ids: TaskIds,
    condition: IfMatch,
    JsonBody(input): JsonBody<AppLinkDto>,
) -> Result<impl IntoResponse, HttpError> {
    change(
        state,
        caller,
        ids.scope(),
        condition,
        input,
        LinkChange::Add,
    )
    .await
}

#[utoipa::path(
    post, path = "/api/v1/projects/{projectId}/tasks/{taskId}/links/unlink", tag = "links",
    operation_id = "unlinkTaskAppLink",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("taskId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "Current task ETag")
    ),
    request_body = AppLinkDto,
    responses(
        (status = 204, description = "Exact reference removed or already absent, returns the current task revision", headers(("ETag" = String))),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Work item not found", body = ErrorResponse),
        (status = 412, description = "Stale work revision", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 428, description = "If-Match required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn unlink_task(
    State(state): State<AppState>,
    caller: Caller,
    ids: TaskIds,
    condition: IfMatch,
    JsonBody(input): JsonBody<AppLinkDto>,
) -> Result<impl IntoResponse, HttpError> {
    change(
        state,
        caller,
        ids.scope(),
        condition,
        input,
        LinkChange::Remove,
    )
    .await
}

#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}/tasks/{taskId}/subtasks/{subtaskId}/links", tag = "links",
    operation_id = "listSubtaskAppLinks",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("taskId" = String, Path, format = "uuid"),
        ("subtaskId" = String, Path, format = "uuid")
    ),
    responses(
        (status = 200, description = "Subtask references and recurrence summaries with the current revision", body = LinkList, headers(("ETag" = String))),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Work item not found", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn list_subtask(
    State(state): State<AppState>,
    caller: Caller,
    ids: SubtaskIds,
) -> Result<impl IntoResponse, HttpError> {
    list(state, caller, ids.scope()).await
}

#[utoipa::path(
    post, path = "/api/v1/projects/{projectId}/tasks/{taskId}/subtasks/{subtaskId}/links", tag = "links",
    operation_id = "addSubtaskAppLink",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("taskId" = String, Path, format = "uuid"),
        ("subtaskId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "Current subtask ETag")
    ),
    request_body = AppLinkDto,
    responses(
        (status = 204, description = "Reference appended, returns the current subtask revision", headers(("ETag" = String))),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Work item not found", body = ErrorResponse),
        (status = 412, description = "Stale work revision", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 428, description = "If-Match required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn add_subtask(
    State(state): State<AppState>,
    caller: Caller,
    ids: SubtaskIds,
    condition: IfMatch,
    JsonBody(input): JsonBody<AppLinkDto>,
) -> Result<impl IntoResponse, HttpError> {
    change(
        state,
        caller,
        ids.scope(),
        condition,
        input,
        LinkChange::Add,
    )
    .await
}

#[utoipa::path(
    post, path = "/api/v1/projects/{projectId}/tasks/{taskId}/subtasks/{subtaskId}/links/unlink", tag = "links",
    operation_id = "unlinkSubtaskAppLink",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("taskId" = String, Path, format = "uuid"),
        ("subtaskId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "Current subtask ETag")
    ),
    request_body = AppLinkDto,
    responses(
        (status = 204, description = "Exact reference removed or already absent, returns the current subtask revision", headers(("ETag" = String))),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Work item not found", body = ErrorResponse),
        (status = 412, description = "Stale work revision", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 428, description = "If-Match required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn unlink_subtask(
    State(state): State<AppState>,
    caller: Caller,
    ids: SubtaskIds,
    condition: IfMatch,
    JsonBody(input): JsonBody<AppLinkDto>,
) -> Result<impl IntoResponse, HttpError> {
    change(
        state,
        caller,
        ids.scope(),
        condition,
        input,
        LinkChange::Remove,
    )
    .await
}
