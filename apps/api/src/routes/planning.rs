use axum::Json;
use axum::extract::{Query, State, rejection::QueryRejection};
use milestones_contracts::{ErrorResponse, ListResponse, TaskDto};
use milestones_core::{DomainError, DomainResult};
use milestones_middleware::{Caller, HttpError};
use serde::Deserialize;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::config::AppState;
use crate::routes::input::{Page, record_id};
use crate::routes::tasks::dto;

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(list))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Selection {
    project_ids: Option<String>,
    goal_ids: Option<String>,
    limit: Option<u32>,
    offset: Option<u32>,
}

fn selectors(field: &str, input: Option<&str>) -> DomainResult<Vec<Uuid>> {
    let Some(input) = input else {
        return Ok(Vec::new());
    };
    // The service bounds the combined selection. Stop parsing once it must reject.
    let mut ids = input
        .split(',')
        .take(51)
        .map(|value| record_id(field, value))
        .collect::<DomainResult<Vec<_>>>()?;
    ids.sort_unstable();
    if ids.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(DomainError::validation("Select each ID once.").with_field(field));
    }
    Ok(ids)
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
        (status = 200, description = "Live tasks and subtasks in unarchived selected projects. Unknown or inaccessible IDs contribute no items.", body = ListResponse<TaskDto>),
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
    Ok(Json(ListResponse {
        items: result
            .items
            .iter()
            .map(|(parent, item)| dto(*parent, item))
            .collect(),
        total: result.total,
    }))
}
