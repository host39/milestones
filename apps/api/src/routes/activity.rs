use axum::Json;
use axum::extract::{Query, State, rejection::QueryRejection};
use milestones_contracts::{
    ActivityActionDto, ActivityDto, ActivitySourceDto, ErrorResponse, ListResponse,
};
use milestones_core::{Activity, ActivityAction, ActivitySource, DomainError, PaginatedResult};
use milestones_middleware::HttpError;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::config::AppState;
use crate::routes::access::CanViewHistory;
use crate::routes::input::{Page, ResourceId, SubtaskIds, TaskIds};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(goals))
        .routes(routes!(projects))
        .routes(routes!(tasks))
        .routes(routes!(subtasks))
}

fn response(page: PaginatedResult<Activity>) -> Json<ListResponse<ActivityDto>> {
    let items = page
        .items
        .into_iter()
        .map(|entry| ActivityDto {
            revision: entry.revision.to_string(),
            actor_user_id: entry.user_id.to_string(),
            source: entry.source.map(|source| match source {
                ActivitySource::Taskies => ActivitySourceDto::Taskies,
            }),
            occurred_at: entry.occurred_at.to_string(),
            action: match entry.action {
                ActivityAction::Created => ActivityActionDto::Created,
                ActivityAction::Updated => ActivityActionDto::Updated,
                ActivityAction::Deleted => ActivityActionDto::Deleted,
            },
            changed_fields: entry
                .changed_fields
                .into_iter()
                .map(str::to_owned)
                .collect(),
        })
        .collect();
    Json(ListResponse {
        items,
        total: page.total,
    })
}

#[utoipa::path(
    get, path = "/api/v1/goals/{goalId}/activity", tag = "goals",
    operation_id = "listGoalActivity",
    security(("bearerAuth" = [])),
    params(("goalId" = String, Path, format = "uuid"), Page),
    responses(
        (status = 200, description = "Goal changes in ascending revision order, including deletion", body = ListResponse<ActivityDto>),
        (status = 400, description = "Invalid ID or pagination", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Goal not found", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn goals(
    State(state): State<AppState>,
    ResourceId(id): ResourceId,
    CanViewHistory(access): CanViewHistory,
    query: Result<Query<Page>, QueryRejection>,
) -> Result<Json<ListResponse<ActivityDto>>, HttpError> {
    let Query(page) =
        query.map_err(|_| DomainError::validation("Use unsigned limit and offset parameters."))?;
    let page = state
        .goals
        .activity(access.owner, id, page.options()?)
        .await?;
    Ok(response(page))
}

#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}/activity", tag = "projects",
    operation_id = "listProjectActivity",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"), Page),
    responses(
        (status = 200, description = "Project changes in ascending revision order, including deletion", body = ListResponse<ActivityDto>),
        (status = 400, description = "Invalid ID or pagination", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Project not found", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn projects(
    State(state): State<AppState>,
    ResourceId(id): ResourceId,
    CanViewHistory(access): CanViewHistory,
    query: Result<Query<Page>, QueryRejection>,
) -> Result<Json<ListResponse<ActivityDto>>, HttpError> {
    let Query(page) =
        query.map_err(|_| DomainError::validation("Use unsigned limit and offset parameters."))?;
    let page = state
        .projects
        .activity(access.owner, id, page.options()?)
        .await?;
    Ok(response(page))
}

#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}/tasks/{taskId}/activity", tag = "tasks",
    operation_id = "listTaskActivity",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"), ("taskId" = String, Path, format = "uuid"), Page),
    responses(
        (status = 200, description = "Task changes in ascending revision order, including deletion", body = ListResponse<ActivityDto>),
        (status = 400, description = "Invalid ID or pagination", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Task not found", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn tasks(
    State(state): State<AppState>,
    ids: TaskIds,
    CanViewHistory(access): CanViewHistory,
    query: Result<Query<Page>, QueryRejection>,
) -> Result<Json<ListResponse<ActivityDto>>, HttpError> {
    let Query(page) =
        query.map_err(|_| DomainError::validation("Use unsigned limit and offset parameters."))?;
    let page = state
        .work
        .activity(access.owner, ids.scope(), page.options()?)
        .await?;
    Ok(response(page))
}

#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}/tasks/{taskId}/subtasks/{subtaskId}/activity", tag = "subtasks",
    operation_id = "listSubtaskActivity",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"), ("taskId" = String, Path, format = "uuid"), ("subtaskId" = String, Path, format = "uuid"), Page),
    responses(
        (status = 200, description = "Subtask changes in ascending revision order, including deletion", body = ListResponse<ActivityDto>),
        (status = 400, description = "Invalid ID or pagination", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Subtask not found", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn subtasks(
    State(state): State<AppState>,
    ids: SubtaskIds,
    CanViewHistory(access): CanViewHistory,
    query: Result<Query<Page>, QueryRejection>,
) -> Result<Json<ListResponse<ActivityDto>>, HttpError> {
    let Query(page) =
        query.map_err(|_| DomainError::validation("Use unsigned limit and offset parameters."))?;
    let page = state
        .work
        .activity(access.owner, ids.scope(), page.options()?)
        .await?;
    Ok(response(page))
}
