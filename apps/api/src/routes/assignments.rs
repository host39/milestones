use axum::Json;
use axum::extract::{Query, State, rejection::QueryRejection};
use axum::http::StatusCode;
use axum::http::header::{ETAG, LOCATION};
use axum::response::IntoResponse;
use jiff::Timestamp;
use milestones_contracts::{
    AssignLabelRequest, DetailsResponse, ErrorResponse, LabelAssignmentDto, ListResponse,
};
use milestones_core::{Access, DomainError, LabelAssignment, WorkScope};
use milestones_middleware::{HttpError, JsonBody};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::fmt::Hyphenated;

use crate::config::AppState;
use crate::routes::access::{CanEdit, CanView};
use crate::routes::input::{AssignmentId, IfMatch, Page, SubtaskIds, TaskIds};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_task, assign_task))
        .routes(routes!(unassign_task))
        .routes(routes!(list_subtask, assign_subtask))
        .routes(routes!(unassign_subtask))
}

fn dto(link: &LabelAssignment) -> LabelAssignmentDto {
    let record = link.record();
    let scope = link.scope();
    let parent_task = scope.parent.task_id();
    LabelAssignmentDto {
        id: link.id().to_string(),
        label_id: link.label_id().to_string(),
        project_id: scope.parent.project_id().to_string(),
        task_id: parent_task.unwrap_or(scope.item_id).to_string(),
        subtask_id: parent_task.map(|_| scope.item_id.to_string()),
        revision: record.revision().to_string(),
        created_at: record.created_at().to_string(),
        updated_at: record.updated_at().to_string(),
    }
}

async fn list(
    state: AppState,
    access: Access,
    scope: WorkScope,
    query: Result<Query<Page>, QueryRejection>,
) -> Result<Json<ListResponse<LabelAssignmentDto>>, HttpError> {
    let Query(page) =
        query.map_err(|_| DomainError::validation("Use unsigned limit and offset parameters."))?;
    let page = state
        .labels
        .assignments(access.owner, scope, page.options()?)
        .await?;
    Ok(Json(ListResponse {
        items: page.items.iter().map(dto).collect(),
        total: page.total,
    }))
}

async fn assign(
    state: AppState,
    access: Access,
    scope: WorkScope,
    input: AssignLabelRequest,
) -> Result<impl IntoResponse, HttpError> {
    let label_id = input
        .label_id
        .parse::<Hyphenated>()
        .map_err(|_| DomainError::validation("Enter a valid label ID.").with_field("labelId"))?;
    let link = state
        .labels
        .assign(
            access.owner,
            scope,
            label_id.into_uuid(),
            None,
            Timestamp::now(),
        )
        .await?;
    let data = dto(&link);
    let task = format!(
        "/api/v1/projects/{}/tasks/{}",
        data.project_id, data.task_id
    );
    let target = match &data.subtask_id {
        Some(id) => format!("{task}/subtasks/{id}"),
        None => task,
    };
    let location = format!("{target}/label-assignments/{}", data.id);
    let etag = format!("\"{}\"", data.revision);
    Ok((
        StatusCode::CREATED,
        [(LOCATION, location), (ETAG, etag)],
        Json(DetailsResponse { data }),
    ))
}

#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}/tasks/{taskId}/label-assignments", tag = "labels",
    operation_id = "listTaskLabelAssignments",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("taskId" = String, Path, format = "uuid"),
        Page
    ),
    responses(
        (status = 200, description = "Label assignments ordered by ID", body = ListResponse<LabelAssignmentDto>),
        (status = 400, description = "Invalid ID or pagination", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Work item not found", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn list_task(
    State(state): State<AppState>,
    ids: TaskIds,
    CanView(access): CanView,
    query: Result<Query<Page>, QueryRejection>,
) -> Result<Json<ListResponse<LabelAssignmentDto>>, HttpError> {
    list(state, access, ids.scope(), query).await
}

#[utoipa::path(
    post, path = "/api/v1/projects/{projectId}/tasks/{taskId}/label-assignments", tag = "labels",
    operation_id = "assignTaskLabel",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("taskId" = String, Path, format = "uuid")
    ),
    request_body = AssignLabelRequest,
    responses(
        (status = 201, description = "Label assigned", body = DetailsResponse<LabelAssignmentDto>,
            headers(("Location" = String), ("ETag" = String))),
        (status = 400, description = "Invalid ID or request", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Work item or label not found", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 422, description = "Duplicate assignment or label outside this project", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn assign_task(
    State(state): State<AppState>,
    ids: TaskIds,
    CanEdit(access): CanEdit,
    JsonBody(input): JsonBody<AssignLabelRequest>,
) -> Result<impl IntoResponse, HttpError> {
    assign(state, access, ids.scope(), input).await
}

#[utoipa::path(
    delete, path = "/api/v1/projects/{projectId}/tasks/{taskId}/label-assignments/{assignmentId}", tag = "labels",
    operation_id = "unassignTaskLabel",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("taskId" = String, Path, format = "uuid"),
        ("assignmentId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "One strong quoted assignment revision")
    ),
    responses(
        (status = 204, description = "Label unassigned"),
        (status = 400, description = "Invalid ID or If-Match", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Assignment not found", body = ErrorResponse),
        (status = 412, description = "Stale revision", body = ErrorResponse),
        (status = 428, description = "If-Match required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn unassign_task(
    State(state): State<AppState>,
    ids: TaskIds,
    CanEdit(access): CanEdit,
    AssignmentId(id): AssignmentId,
    condition: IfMatch,
) -> Result<StatusCode, HttpError> {
    state
        .labels
        .unassign(ids.scope(), condition.edit_in(access, id))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}/tasks/{taskId}/subtasks/{subtaskId}/label-assignments", tag = "labels",
    operation_id = "listSubtaskLabelAssignments",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("taskId" = String, Path, format = "uuid"),
        ("subtaskId" = String, Path, format = "uuid"),
        Page
    ),
    responses(
        (status = 200, description = "Label assignments ordered by ID", body = ListResponse<LabelAssignmentDto>),
        (status = 400, description = "Invalid ID or pagination", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Work item not found", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn list_subtask(
    State(state): State<AppState>,
    ids: SubtaskIds,
    CanView(access): CanView,
    query: Result<Query<Page>, QueryRejection>,
) -> Result<Json<ListResponse<LabelAssignmentDto>>, HttpError> {
    list(state, access, ids.scope(), query).await
}

#[utoipa::path(
    post, path = "/api/v1/projects/{projectId}/tasks/{taskId}/subtasks/{subtaskId}/label-assignments", tag = "labels",
    operation_id = "assignSubtaskLabel",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("taskId" = String, Path, format = "uuid"),
        ("subtaskId" = String, Path, format = "uuid")
    ),
    request_body = AssignLabelRequest,
    responses(
        (status = 201, description = "Label assigned", body = DetailsResponse<LabelAssignmentDto>,
            headers(("Location" = String), ("ETag" = String))),
        (status = 400, description = "Invalid ID or request", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Work item or label not found", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 422, description = "Duplicate assignment or label outside this project", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn assign_subtask(
    State(state): State<AppState>,
    ids: SubtaskIds,
    CanEdit(access): CanEdit,
    JsonBody(input): JsonBody<AssignLabelRequest>,
) -> Result<impl IntoResponse, HttpError> {
    assign(state, access, ids.scope(), input).await
}

#[utoipa::path(
    delete, path = "/api/v1/projects/{projectId}/tasks/{taskId}/subtasks/{subtaskId}/label-assignments/{assignmentId}", tag = "labels",
    operation_id = "unassignSubtaskLabel",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("taskId" = String, Path, format = "uuid"),
        ("subtaskId" = String, Path, format = "uuid"),
        ("assignmentId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "One strong quoted assignment revision")
    ),
    responses(
        (status = 204, description = "Label unassigned"),
        (status = 400, description = "Invalid ID or If-Match", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Assignment not found", body = ErrorResponse),
        (status = 412, description = "Stale revision", body = ErrorResponse),
        (status = 428, description = "If-Match required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn unassign_subtask(
    State(state): State<AppState>,
    ids: SubtaskIds,
    CanEdit(access): CanEdit,
    AssignmentId(id): AssignmentId,
    condition: IfMatch,
) -> Result<StatusCode, HttpError> {
    state
        .labels
        .unassign(ids.scope(), condition.edit_in(access, id))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
