use axum::Json;
use axum::extract::{Query, State, rejection::QueryRejection};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use milestones_contracts::{
    CreateTaskRequest, DetailsResponse, ErrorResponse, ListResponse, PatchTaskRequest, TaskDto,
};
use milestones_middleware::{HttpError, JsonBody};
use utoipa_axum::router::{OpenApiRouter, UtoipaMethodRouterExt};
use utoipa_axum::routes;

use crate::access::{CanEdit, CanView};
use crate::input::{Filters, IfMatch, Page, SubtaskIds, TaskIds};
use crate::tasks::input::changes;
use crate::tasks::{create_item, details, list_items};
use crate::{Planning, text_body_limit};

pub fn router() -> OpenApiRouter<Planning> {
    let limit = text_body_limit(1);
    OpenApiRouter::new()
        .routes(routes!(list))
        .routes(routes!(create).map(|method| method.route_layer(limit)))
        .routes(routes!(get, delete))
        .routes(routes!(patch).map(|method| method.route_layer(limit)))
}

#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}/tasks/{taskId}/subtasks", tag = "subtasks",
    operation_id = "listSubtasks",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"), ("taskId" = String, Path, format = "uuid"), Page, Filters),
    responses(
        (status = 200, description = "Live subtasks ordered by order and ID", body = ListResponse<TaskDto>),
        (status = 400, description = "Invalid ID, pagination or filter", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Parent task not found", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn list(
    State(state): State<Planning>,
    ids: TaskIds,
    CanView(access): CanView,
    query: Result<Query<Filters>, QueryRejection>,
) -> Result<Json<ListResponse<TaskDto>>, HttpError> {
    list_items(state, access, ids.into_parent(), query).await
}

/// Create a subtask in Todo.
#[utoipa::path(
    post, path = "/api/v1/projects/{projectId}/tasks/{taskId}/subtasks", tag = "subtasks",
    operation_id = "createSubtask",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("taskId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "Current task ETag")
    ),
    request_body = CreateTaskRequest,
    responses(
        (status = 201, description = "Subtask created", body = DetailsResponse<TaskDto>,
            headers(("Location" = String), ("ETag" = String))),
        (status = 400, description = "Invalid ID, subtask or If-Match", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Parent task not found", body = ErrorResponse),
        (status = 412, description = "Stale task revision", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 422, description = "Business rule violation", body = ErrorResponse),
        (status = 428, description = "If-Match required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn create(
    State(state): State<Planning>,
    ids: TaskIds,
    CanEdit(access): CanEdit,
    condition: IfMatch,
    JsonBody(input): JsonBody<CreateTaskRequest>,
) -> Result<impl IntoResponse, HttpError> {
    create_item(state, access, ids.into_parent(), condition, input).await
}

#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}/tasks/{taskId}/subtasks/{subtaskId}", tag = "subtasks",
    operation_id = "getSubtask",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"),
        ("taskId" = String, Path, format = "uuid"),
        ("subtaskId" = String, Path, format = "uuid")),
    responses(
        (status = 200, description = "Current subtask", body = DetailsResponse<TaskDto>, headers(("ETag" = String))),
        (status = 400, description = "Invalid ID", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Subtask not found", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn get(
    State(state): State<Planning>,
    ids: SubtaskIds,
    CanView(access): CanView,
) -> Result<impl IntoResponse, HttpError> {
    let task = state
        .work
        .get(access.owner, ids.parent, ids.subtask_id)
        .await?;
    Ok(details(ids.parent, &task))
}

#[utoipa::path(
    patch, path = "/api/v1/projects/{projectId}/tasks/{taskId}/subtasks/{subtaskId}", tag = "subtasks",
    operation_id = "patchSubtask",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("taskId" = String, Path, format = "uuid"),
        ("subtaskId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "Current subtask ETag")
    ),
    request_body = PatchTaskRequest,
    responses(
        (status = 200, description = "Updated subtask", body = DetailsResponse<TaskDto>, headers(("ETag" = String))),
        (status = 400, description = "Invalid ID, patch or If-Match", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Subtask not found", body = ErrorResponse),
        (status = 412, description = "Stale revision", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 422, description = "Business rule violation", body = ErrorResponse),
        (status = 428, description = "If-Match required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn patch(
    State(state): State<Planning>,
    ids: SubtaskIds,
    CanEdit(access): CanEdit,
    condition: IfMatch,
    JsonBody(input): JsonBody<PatchTaskRequest>,
) -> Result<impl IntoResponse, HttpError> {
    let edit = condition.edit_in(access, ids.subtask_id);
    let task = state.work.update(ids.parent, edit, changes(input)?).await?;
    Ok(details(ids.parent, &task))
}

#[utoipa::path(
    delete, path = "/api/v1/projects/{projectId}/tasks/{taskId}/subtasks/{subtaskId}", tag = "subtasks",
    operation_id = "deleteSubtask",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("taskId" = String, Path, format = "uuid"),
        ("subtaskId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "Current subtask ETag")
    ),
    responses(
        (status = 204, description = "Subtask deleted"),
        (status = 400, description = "Invalid ID or If-Match", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Subtask not found", body = ErrorResponse),
        (status = 412, description = "Stale revision", body = ErrorResponse),
        (status = 422, description = "Business rule violation", body = ErrorResponse),
        (status = 428, description = "If-Match required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn delete(
    State(state): State<Planning>,
    ids: SubtaskIds,
    CanEdit(access): CanEdit,
    condition: IfMatch,
) -> Result<StatusCode, HttpError> {
    let edit = condition.edit_in(access, ids.subtask_id);
    state.work.delete(ids.parent, edit).await?;
    Ok(StatusCode::NO_CONTENT)
}
