use axum::extract::{Query, State, rejection::QueryRejection};
use axum::http::StatusCode;
use axum::middleware::from_fn;
use axum::{Extension, Json};
use milestones_contracts::{
    DetailsResponse, ErrorResponse, ListResponse, SetTaskAssigneeRequest, TaskAssigneeDto,
    TaskAssignmentDto,
};
use milestones_core::{AssignmentScope, DomainError};
use milestones_middleware::{Caller, HttpError, JsonBody, ShareRecipients};
use rsauth::RsAuth;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::config::AppState;
use crate::routes::check_expected_owner;
use crate::routes::input::{Page, TaskIds};

pub fn router(auth: &RsAuth) -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(get, put, delete))
        .route_layer(Extension(ShareRecipients::new(auth)))
        .route_layer(from_fn(check_expected_owner))
}

fn scope(caller: Caller, ids: TaskIds) -> AssignmentScope {
    AssignmentScope {
        owner: caller.user_id,
        project: ids.project_id,
        task: ids.task_id,
    }
}

#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}/tasks/{taskId}/assignee", tag = "tasks",
    operation_id = "getTaskAssignment",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"), ("taskId" = String, Path, format = "uuid"), Page),
    responses(
        (status = 200, description = "Current task assignee and eligible project members", body = DetailsResponse<TaskAssignmentDto>),
        (status = 400, description = "Invalid IDs or pagination", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Task unavailable", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse)
    )
)]
async fn get(
    State(state): State<AppState>,
    Extension(members): Extension<ShareRecipients>,
    caller: Caller,
    ids: TaskIds,
    page: Result<Query<Page>, QueryRejection>,
) -> Result<Json<DetailsResponse<TaskAssignmentDto>>, HttpError> {
    let Query(page) = page.map_err(|_| DomainError::validation("Enter valid pagination."))?;
    let assignment = state
        .work
        .task_assignment(scope(caller, ids), page.options()?)
        .await?;
    let mut ids = assignment.candidates.items.clone();
    ids.extend(assignment.assignee);
    ids.sort_unstable();
    ids.dedup();
    let names = members.active_member_names(&ids).await?;
    let assignee = assignment.assignee.map(|id| TaskAssigneeDto {
        id: id.to_string(),
        display_name: names.get(&id).cloned(),
    });
    let items = assignment
        .candidates
        .items
        .into_iter()
        .filter_map(|id| {
            names.get(&id).map(|name| TaskAssigneeDto {
                id: id.to_string(),
                display_name: Some(name.clone()),
            })
        })
        .collect();
    Ok(Json(DetailsResponse {
        data: TaskAssignmentDto {
            assignee,
            candidates: ListResponse {
                items,
                total: assignment.candidates.total,
            },
        },
    }))
}

#[utoipa::path(
    put, path = "/api/v1/projects/{projectId}/tasks/{taskId}/assignee", tag = "tasks",
    operation_id = "setTaskAssignee",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"), ("taskId" = String, Path, format = "uuid")),
    request_body = SetTaskAssigneeRequest,
    responses(
        (status = 204, description = "Task assigned to an active member with task read access"),
        (status = 400, description = "Invalid IDs or body", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Task or eligible member unavailable", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse)
    )
)]
async fn put(
    State(state): State<AppState>,
    Extension(members): Extension<ShareRecipients>,
    caller: Caller,
    ids: TaskIds,
    JsonBody(input): JsonBody<SetTaskAssigneeRequest>,
) -> Result<StatusCode, HttpError> {
    let assignee = Uuid::parse_str(&input.assignee_id).map_err(|_| {
        DomainError::validation("Enter a valid assignee ID.").with_field("assigneeId")
    })?;
    let scope = scope(caller, ids);
    state.work.require_assignee(scope, assignee).await?;
    members.require_active(assignee).await?;
    state.work.set_assignee(scope, Some(assignee)).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    delete, path = "/api/v1/projects/{projectId}/tasks/{taskId}/assignee", tag = "tasks",
    operation_id = "clearTaskAssignee",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"), ("taskId" = String, Path, format = "uuid")),
    responses(
        (status = 204, description = "Task assignment cleared"),
        (status = 400, description = "Invalid IDs", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Task unavailable", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse)
    )
)]
async fn delete(
    State(state): State<AppState>,
    caller: Caller,
    ids: TaskIds,
) -> Result<StatusCode, HttpError> {
    state.work.set_assignee(scope(caller, ids), None).await?;
    Ok(StatusCode::NO_CONTENT)
}
