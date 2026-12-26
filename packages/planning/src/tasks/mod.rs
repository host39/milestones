mod input;
mod subtasks;

use axum::Json;
use axum::extract::{Query, State, rejection::QueryRejection};
use axum::http::StatusCode;
use axum::http::header::{ETAG, LOCATION};
use axum::response::IntoResponse;
use milestones_contracts::{
    CreateTaskRequest, DetailsResponse, ErrorResponse, ListResponse, PatchTaskRequest,
    PatchTasksRequest, PriorityDto, RelocateTaskRequest, TaskDto, TaskStatusDto,
};
use milestones_core::{
    Access, DomainError, Estimate, Priority, Role, TaskStatus, WorkHeader, WorkParent,
};
use milestones_middleware::{Caller, HttpError, JsonBody};
use utoipa_axum::router::{OpenApiRouter, UtoipaMethodRouterExt};
use utoipa_axum::routes;
use uuid::Uuid;

use crate::access::{CanEdit, CanView};
use crate::input::{Filters, IfMatch, Page, ProjectId, ResourceId, TaskIds};
pub(crate) use crate::tasks::input::status;
use crate::tasks::input::{changes, fields};
use crate::{Planning, text_body_limit};

pub fn router() -> OpenApiRouter<Planning> {
    let limit = text_body_limit(1);
    OpenApiRouter::new()
        .routes(routes!(list, patch_tasks))
        .routes(routes!(create).map(|method| method.route_layer(limit)))
        .routes(routes!(get, delete))
        .routes(routes!(patch).map(|method| method.route_layer(limit)))
        .routes(routes!(lookup))
        .routes(routes!(relocate))
        .merge(subtasks::router())
        .route_layer(axum::middleware::from_fn(crate::check_expected_owner))
}

pub(super) fn priority_dto(value: Priority) -> PriorityDto {
    match value {
        Priority::Low => PriorityDto::Low,
        Priority::Medium => PriorityDto::Medium,
        Priority::High => PriorityDto::High,
        Priority::Urgent => PriorityDto::Urgent,
    }
}

pub(super) fn status_dto(value: TaskStatus) -> TaskStatusDto {
    match value {
        TaskStatus::Todo => TaskStatusDto::Todo,
        TaskStatus::InProgress => TaskStatusDto::InProgress,
        TaskStatus::Done => TaskStatusDto::Done,
    }
}

pub(crate) fn dto(parent: WorkParent, item: &WorkHeader) -> TaskDto {
    let record = item.record();
    let fields = item.fields();
    let details = &fields.details;
    TaskDto {
        id: item.id().to_string(),
        project_id: parent.project_id().to_string(),
        parent_task_id: parent.task_id().map(|id| id.to_string()),
        title: fields.title.clone(),
        description: details.description.clone(),
        priority: priority_dto(details.priority),
        order: fields.order,
        estimate: details.estimate.map(Estimate::points),
        tracked_minutes: details.tracked_minutes,
        start: details.schedule.start().map(|date| date.to_string()),
        end: details.schedule.end().map(|date| date.to_string()),
        status: status_dto(item.status()),
        assignees: item.assignees().iter().map(Uuid::to_string).collect(),
        revision: record.revision().to_string(),
        created_at: record.created_at().to_string(),
        updated_at: record.updated_at().to_string(),
    }
}

pub(super) fn details(parent: WorkParent, item: &WorkHeader) -> impl IntoResponse + use<> {
    let data = dto(parent, item);
    let etag = format!("\"{}\"", data.revision);
    ([(ETAG, etag)], Json(DetailsResponse { data }))
}

#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}/tasks", tag = "tasks",
    operation_id = "listTasks",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"), Page, Filters),
    responses(
        (status = 200, description = "Live tasks ordered by order and ID", body = ListResponse<TaskDto>),
        (status = 400, description = "Invalid project ID, pagination or filter", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Project not found", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn list(
    State(state): State<Planning>,
    ResourceId(project_id): ResourceId,
    CanView(access): CanView,
    query: Result<Query<Filters>, QueryRejection>,
) -> Result<Json<ListResponse<TaskDto>>, HttpError> {
    list_items(state, access, WorkParent::Project(project_id), query).await
}

async fn list_items(
    state: Planning,
    access: Access,
    parent: WorkParent,
    query: Result<Query<Filters>, QueryRejection>,
) -> Result<Json<ListResponse<TaskDto>>, HttpError> {
    let Query(filters) =
        query.map_err(|_| DomainError::validation("Enter valid task filters and pagination."))?;
    let (filter, page) = filters.siblings(access.actor)?;
    let page = state
        .work
        .filtered(access.owner, parent, filter, page)
        .await?;
    Ok(Json(ListResponse {
        items: page.items.iter().map(|item| dto(parent, item)).collect(),
        total: page.total,
    }))
}

/// Create a task in the requested status, defaulting to Todo.
#[utoipa::path(
    post, path = "/api/v1/projects/{projectId}/tasks", tag = "tasks",
    operation_id = "createTask",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "Current project ETag")
    ),
    request_body = CreateTaskRequest,
    responses(
        (status = 201, description = "Task created", body = DetailsResponse<TaskDto>,
            headers(("Location" = String), ("ETag" = String))),
        (status = 400, description = "Invalid project ID, task or If-Match", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Project not found", body = ErrorResponse),
        (status = 412, description = "Stale project revision", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 422, description = "Business rule violation", body = ErrorResponse),
        (status = 428, description = "If-Match required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn create(
    State(state): State<Planning>,
    ResourceId(project_id): ResourceId,
    CanEdit(access): CanEdit,
    condition: IfMatch,
    JsonBody(input): JsonBody<CreateTaskRequest>,
) -> Result<impl IntoResponse, HttpError> {
    create_item(
        state,
        access,
        WorkParent::Project(project_id),
        condition,
        input,
    )
    .await
}

async fn create_item(
    state: Planning,
    access: Access,
    parent: WorkParent,
    condition: IfMatch,
    input: CreateTaskRequest,
) -> Result<impl IntoResponse, HttpError> {
    let edit = condition.edit_in(access, parent.id());
    let initial_status = input.status.map(status).unwrap_or(TaskStatus::Todo);
    let task = state
        .work
        .create_with_status(parent, edit, None, fields(input)?, initial_status)
        .await?;
    let location = match parent {
        WorkParent::Project(project_id) => {
            format!("/api/v1/projects/{project_id}/tasks/{}", task.id())
        }
        WorkParent::Task {
            project_id,
            task_id,
        } => format!(
            "/api/v1/projects/{project_id}/tasks/{task_id}/subtasks/{}",
            task.id()
        ),
    };
    Ok((
        StatusCode::CREATED,
        [(LOCATION, location)],
        details(parent, &task),
    ))
}

#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}/tasks/{taskId}", tag = "tasks",
    operation_id = "getTask",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"),
        ("taskId" = String, Path, format = "uuid")),
    responses(
        (status = 200, description = "Current task", body = DetailsResponse<TaskDto>, headers(("ETag" = String))),
        (status = 400, description = "Invalid ID", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Task not found", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn get(
    State(state): State<Planning>,
    ids: TaskIds,
    CanView(access): CanView,
) -> Result<impl IntoResponse, HttpError> {
    let parent = WorkParent::Project(ids.project_id);
    let task = state.work.get(access.owner, parent, ids.task_id).await?;
    Ok(details(parent, &task))
}

#[utoipa::path(
    get, path = "/api/v1/tasks/{taskId}", tag = "tasks",
    operation_id = "lookupTask",
    security(("bearerAuth" = [])),
    params(("taskId" = String, Path, format = "uuid")),
    responses(
        (status = 200, description = "Task or subtask with its parent context", body = DetailsResponse<TaskDto>, headers(("ETag" = String))),
        (status = 400, description = "Invalid task ID", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Task not found", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn lookup(
    State(state): State<Planning>,
    caller: Caller,
    ResourceId(id): ResourceId,
) -> Result<impl IntoResponse, HttpError> {
    let access = state
        .sharing
        .work_access(caller.user_id, id, Role::Viewer)
        .await?;
    let (parent, task) = state.work.lookup(access.owner, id).await?;
    Ok(details(parent, &task))
}

#[utoipa::path(
    patch, path = "/api/v1/projects/{projectId}/tasks/{taskId}", tag = "tasks",
    operation_id = "patchTask",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("taskId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "Current task ETag")
    ),
    request_body = PatchTaskRequest,
    responses(
        (status = 200, description = "Updated task", body = DetailsResponse<TaskDto>, headers(("ETag" = String))),
        (status = 400, description = "Invalid ID, patch or If-Match", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Task not found", body = ErrorResponse),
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
    ids: TaskIds,
    CanEdit(access): CanEdit,
    condition: IfMatch,
    JsonBody(input): JsonBody<PatchTaskRequest>,
) -> Result<impl IntoResponse, HttpError> {
    let parent = WorkParent::Project(ids.project_id);
    let edit = condition.edit_in(access, ids.task_id);
    let task = state.work.update(parent, edit, changes(input)?).await?;
    Ok(details(parent, &task))
}

#[utoipa::path(
    delete, path = "/api/v1/projects/{projectId}/tasks/{taskId}", tag = "tasks",
    operation_id = "deleteTask",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("taskId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "Current task ETag")
    ),
    responses(
        (status = 204, description = "Task deleted"),
        (status = 400, description = "Invalid ID or If-Match", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Task not found", body = ErrorResponse),
        (status = 412, description = "Stale revision", body = ErrorResponse),
        (status = 422, description = "Business rule violation", body = ErrorResponse),
        (status = 428, description = "If-Match required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn delete(
    State(state): State<Planning>,
    ids: TaskIds,
    CanEdit(access): CanEdit,
    condition: IfMatch,
) -> Result<StatusCode, HttpError> {
    let edit = condition.edit_in(access, ids.task_id);
    state
        .work
        .delete(WorkParent::Project(ids.project_id), edit)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Move a task to another project of the caller, with its subtasks, comments, files, links,
/// dependencies and shared labels. Labels and custom values of the first project stay behind, and
/// so do people who cannot open the new one. Giving more people access requires confirmation.
#[utoipa::path(
    post, path = "/api/v1/projects/{projectId}/tasks/{taskId}/move", tag = "tasks",
    operation_id = "moveTaskToProject",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("taskId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "Current task ETag")
    ),
    request_body = RelocateTaskRequest,
    responses(
        (status = 200, description = "Task in its new project", body = DetailsResponse<TaskDto>, headers(("ETag" = String))),
        (status = 400, description = "Invalid ID or If-Match, or the task is already there", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Task not found, or a project that the caller does not own", body = ErrorResponse),
        (status = 412, description = "Stale revision", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 422, description = "One of the projects is archived or the move needs sharing confirmation", body = ErrorResponse),
        (status = 428, description = "If-Match required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn relocate(
    State(state): State<Planning>,
    ids: TaskIds,
    caller: Caller,
    condition: IfMatch,
    JsonBody(input): JsonBody<RelocateTaskRequest>,
) -> Result<impl IntoResponse, HttpError> {
    let target = Uuid::try_parse(&input.project_id).map_err(|_| {
        DomainError::validation("Enter a valid project ID.").with_field("projectId")
    })?;
    let edit = condition.edit(caller.user_id, ids.task_id);
    let task = state
        .work
        .relocate(
            ids.project_id,
            target,
            edit,
            input.confirm_sharing.unwrap_or_default(),
        )
        .await?;
    Ok(details(WorkParent::Project(target), &task))
}

#[utoipa::path(
    patch, path = "/api/v1/projects/{projectId}/tasks", tag = "tasks",
    operation_id = "patchTasks",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid")),
    request_body = PatchTasksRequest,
    responses(
        (status = 200, description = "Selected tasks in ID order after one atomic update", body = ListResponse<TaskDto>),
        (status = 400, description = "Invalid selection or changes", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Project or task not found", body = ErrorResponse),
        (status = 412, description = "Stale task revision", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 422, description = "Business rule violation", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn patch_tasks(
    State(state): State<Planning>,
    ProjectId(project_id): ProjectId,
    CanEdit(access): CanEdit,
    JsonBody(request): JsonBody<PatchTasksRequest>,
) -> Result<Json<ListResponse<TaskDto>>, HttpError> {
    let batch = input::batch(access, request)?;
    let items = state.work.patch_tasks(project_id, batch).await?;
    let parent = WorkParent::Project(project_id);
    Ok(Json(ListResponse {
        total: items.len() as u64,
        items: items.iter().map(|item| dto(parent, item)).collect(),
    }))
}
