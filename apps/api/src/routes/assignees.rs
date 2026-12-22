//! Who works on a task or subtask of a shared project.

use axum::extract::State;
use axum::middleware::from_fn;
use axum::response::IntoResponse;
use milestones_contracts::{DetailsResponse, ErrorResponse, SetAssigneesRequest, TaskDto};
use milestones_core::{DomainError, Edit, WorkParent};
use milestones_middleware::{HttpError, JsonBody};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::config::AppState;
use crate::routes::access::CanEdit;
use crate::routes::check_expected_owner;
use crate::routes::input::{IfMatch, SubtaskIds, TaskIds};
use crate::routes::tasks::details;

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(task))
        .routes(routes!(subtask))
        .route_layer(from_fn(check_expected_owner))
}

async fn replace(
    state: &AppState,
    parent: WorkParent,
    edit: Edit,
    input: SetAssigneesRequest,
) -> Result<impl IntoResponse + use<>, HttpError> {
    let accounts = input
        .account_ids
        .iter()
        .map(|id| Uuid::try_parse(id))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| {
            DomainError::validation("Enter valid account IDs.").with_field("accountIds")
        })?;
    let item = state.work.assign(parent, edit, accounts).await?;
    Ok(details(parent, &item))
}

#[utoipa::path(
    put, path = "/api/v1/projects/{projectId}/tasks/{taskId}/assignees", tag = "tasks",
    operation_id = "setTaskAssignees",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("taskId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "Current task ETag")
    ),
    request_body = SetAssigneesRequest,
    responses(
        (status = 200, description = "Updated task", body = DetailsResponse<TaskDto>, headers(("ETag" = String))),
        (status = 400, description = "Invalid IDs or If-Match, too many people, or someone outside the project", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "The caller can only view the project", body = ErrorResponse),
        (status = 404, description = "Task not found", body = ErrorResponse),
        (status = 412, description = "Stale revision or signed-in account changed", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 428, description = "If-Match required", body = ErrorResponse)
    )
)]
async fn task(
    State(state): State<AppState>,
    ids: TaskIds,
    CanEdit(access): CanEdit,
    condition: IfMatch,
    JsonBody(input): JsonBody<SetAssigneesRequest>,
) -> Result<impl IntoResponse, HttpError> {
    let edit = condition.edit_in(access, ids.task_id);
    replace(&state, WorkParent::Project(ids.project_id), edit, input).await
}

#[utoipa::path(
    put, path = "/api/v1/projects/{projectId}/tasks/{taskId}/subtasks/{subtaskId}/assignees", tag = "tasks",
    operation_id = "setSubtaskAssignees",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("taskId" = String, Path, format = "uuid"),
        ("subtaskId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "Current subtask ETag")
    ),
    request_body = SetAssigneesRequest,
    responses(
        (status = 200, description = "Updated subtask", body = DetailsResponse<TaskDto>, headers(("ETag" = String))),
        (status = 400, description = "Invalid IDs or If-Match, too many people, or someone outside the project", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "The caller can only view the project", body = ErrorResponse),
        (status = 404, description = "Subtask not found", body = ErrorResponse),
        (status = 412, description = "Stale revision or signed-in account changed", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 428, description = "If-Match required", body = ErrorResponse)
    )
)]
async fn subtask(
    State(state): State<AppState>,
    ids: SubtaskIds,
    CanEdit(access): CanEdit,
    condition: IfMatch,
    JsonBody(input): JsonBody<SetAssigneesRequest>,
) -> Result<impl IntoResponse, HttpError> {
    let edit = condition.edit_in(access, ids.subtask_id);
    replace(&state, ids.parent, edit, input).await
}
