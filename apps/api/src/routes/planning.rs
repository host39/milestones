use axum::Json;
use axum::extract::{Query, State, rejection::QueryRejection};
use axum::response::IntoResponse;
use milestones_contracts::{ErrorResponse, ListResponse, TaskDto};
use milestones_core::{DomainError, PaginatedResult, WorkHeader, WorkParent};
use milestones_middleware::{Caller, HttpError};
use serde::Deserialize;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::config::AppState;
use crate::routes::OWNER_HEADER;
use crate::routes::input::{Page, selectors};
use crate::routes::tasks::dto;

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list))
        .routes(routes!(open_tasks))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Selection {
    project_ids: Option<String>,
    goal_ids: Option<String>,
    limit: Option<u32>,
    offset: Option<u32>,
}

#[utoipa::path(
    get, path = "/api/v1/planning/tasks", tag = "tasks",
    operation_id = "listPlanningTasks",
    security(("bearerAuth" = [])),
    params(
        ("projectIds" = Option<String>, Query, description = "Comma-separated project UUIDv7 IDs. Combined with goalIds as a union. Supply 1 to 50 IDs across both selectors."),
        ("goalIds" = Option<String>, Query, description = "Comma-separated goal UUIDv7 IDs. Includes projects under those goals. Combined with projectIds as a union."),
        Page
    ),
    responses(
        (status = 200, description = "Live tasks and subtasks in unarchived selected projects, shared ones included. Unknown or inaccessible IDs contribute no items.", body = ListResponse<TaskDto>),
        (status = 400, description = "Invalid selectors or pagination", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn list(
    State(state): State<AppState>,
    caller: Caller,
    query: Result<Query<Selection>, QueryRejection>,
) -> Result<Json<ListResponse<TaskDto>>, HttpError> {
    let Query(selection) =
        query.map_err(|_| DomainError::validation("Use valid selectors and pagination."))?;
    let projects = selectors("projectIds", selection.project_ids.as_deref())?;
    let goals = selectors("goalIds", selection.goal_ids.as_deref())?;
    let page = Page {
        limit: selection.limit,
        offset: selection.offset,
    }
    .options()?;
    let result = state
        .work
        .planning_tasks(caller.user_id, &projects, &goals, page)
        .await?;
    Ok(task_page(&result))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OpenTasks {
    #[serde(default)]
    assigned_to_me: bool,
    limit: Option<u32>,
    offset: Option<u32>,
}

#[utoipa::path(
    get, path = "/api/v1/planning/open-tasks", tag = "tasks",
    operation_id = "listOpenTasks",
    security(("bearerAuth" = [])),
    params(
        ("assignedToMe" = Option<bool>, Query, description = "Only tasks assigned to the caller, or with an open subtask that is."),
        Page
    ),
    responses(
        (status = 200, description = "Open top-level tasks in active projects, shared ones included, earliest due first, undated last. Ties use project ID, task order and ID.", body = ListResponse<TaskDto>,
            headers(("X-Milestones-Owner" = String, description = "Authenticated account UUID for this page"))),
        (status = 400, description = "Invalid pagination", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn open_tasks(
    State(state): State<AppState>,
    caller: Caller,
    query: Result<Query<OpenTasks>, QueryRejection>,
) -> Result<impl IntoResponse, HttpError> {
    let Query(query) = query.map_err(|_| {
        DomainError::validation(
            "Use assignedToMe with true or false, and unsigned limit and offset.",
        )
    })?;
    let page = Page {
        limit: query.limit,
        offset: query.offset,
    }
    .options()?;
    let result = state
        .work
        .open_tasks(caller.user_id, query.assigned_to_me, page)
        .await?;
    Ok((
        [(OWNER_HEADER, caller.user_id.to_string())],
        task_page(&result),
    ))
}

fn task_page(result: &PaginatedResult<(WorkParent, WorkHeader)>) -> Json<ListResponse<TaskDto>> {
    Json(ListResponse {
        items: result
            .items
            .iter()
            .map(|(parent, item)| dto(*parent, item))
            .collect(),
        total: result.total,
    })
}
