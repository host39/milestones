use axum::extract::{Query, State, rejection::QueryRejection};
use axum::http::StatusCode;
use axum::middleware::from_fn;
use axum::{Extension, Json};
use milestones_contracts::{
    DetailsResponse, ErrorResponse, ListResponse, ProjectReaderDto, SharedProjectDto, SharedTaskDto,
};
use milestones_core::{DomainError, SharedProject, SharedTask};
use milestones_middleware::{Caller, HttpError, ShareRecipients};
use rsauth::RsAuth;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::config::AppState;
use crate::routes::check_expected_owner;
use crate::routes::input::{Page, ReaderIds, ResourceId};
use crate::routes::projects::status_dto;
use crate::routes::tasks::{priority_dto, status_dto as task_status};

pub fn router(auth: &RsAuth) -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_shared))
        .routes(routes!(shared))
        .routes(routes!(shared_tasks))
        .routes(routes!(list_readers))
        .routes(routes!(grant_read, revoke_read))
        .routes(routes!(grant_tasks))
        .route_layer(Extension(ShareRecipients::new(auth)))
        .route_layer(from_fn(check_expected_owner))
}

fn summary(project: SharedProject) -> SharedProjectDto {
    SharedProjectDto {
        id: project.id.to_string(),
        title: project.title,
        description: project.description,
        status: status_dto(project.status),
        start: project.schedule.start().map(|day| day.to_string()),
        end: project.schedule.end().map(|day| day.to_string()),
    }
}

fn task(item: SharedTask) -> SharedTaskDto {
    SharedTaskDto {
        id: item.id.to_string(),
        title: item.title,
        status: task_status(item.status),
        priority: priority_dto(item.priority),
        start: item.schedule.start().map(|day| day.to_string()),
        end: item.schedule.end().map(|day| day.to_string()),
    }
}

#[utoipa::path(
    get, path = "/api/v1/shared-projects", tag = "projects",
    operation_id = "listSharedProjects",
    security(("bearerAuth" = [])),
    params(Page),
    responses(
        (status = 200, description = "Active project summaries shared with the caller", body = ListResponse<SharedProjectDto>),
        (status = 400, description = "Invalid pagination", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn list_shared(
    State(state): State<AppState>,
    caller: Caller,
    page: Result<Query<Page>, QueryRejection>,
) -> Result<Json<ListResponse<SharedProjectDto>>, HttpError> {
    let Query(page) = page.map_err(|_| DomainError::validation("Enter valid pagination."))?;
    let result = state
        .projects
        .list_shared(caller.user_id, page.options()?)
        .await?;
    Ok(Json(ListResponse {
        items: result.items.into_iter().map(summary).collect(),
        total: result.total,
    }))
}

#[utoipa::path(
    get, path = "/api/v1/shared-projects/{projectId}", tag = "projects",
    operation_id = "getSharedProject",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid")),
    responses(
        (status = 200, description = "Project summary shared with the caller", body = DetailsResponse<SharedProjectDto>),
        (status = 400, description = "Invalid project ID", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Project unavailable or not shared with the caller", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn shared(
    State(state): State<AppState>,
    caller: Caller,
    ResourceId(project): ResourceId,
) -> Result<Json<DetailsResponse<SharedProjectDto>>, HttpError> {
    let project = state.projects.shared(caller.user_id, project).await?;
    Ok(Json(DetailsResponse {
        data: summary(project),
    }))
}

#[utoipa::path(
    get, path = "/api/v1/shared-projects/{projectId}/tasks", tag = "projects",
    operation_id = "listSharedProjectTasks",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"), Page),
    responses(
        (status = 200, description = "Top-level task summaries shared with the caller", body = ListResponse<SharedTaskDto>),
        (status = 400, description = "Invalid project ID or pagination", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Project unavailable or task access missing", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn shared_tasks(
    State(state): State<AppState>,
    caller: Caller,
    ResourceId(project): ResourceId,
    page: Result<Query<Page>, QueryRejection>,
) -> Result<Json<ListResponse<SharedTaskDto>>, HttpError> {
    let Query(page) = page.map_err(|_| DomainError::validation("Enter valid pagination."))?;
    let result = state
        .projects
        .list_shared_tasks(caller.user_id, project, page.options()?)
        .await?;
    Ok(Json(ListResponse {
        items: result.items.into_iter().map(task).collect(),
        total: result.total,
    }))
}

#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}/readers", tag = "projects",
    operation_id = "listProjectReaders",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"), Page),
    responses(
        (status = 200, description = "Owner's project read grants", body = ListResponse<ProjectReaderDto>),
        (status = 400, description = "Invalid project ID or pagination", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Project unavailable", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn list_readers(
    State(state): State<AppState>,
    caller: Caller,
    ResourceId(project): ResourceId,
    page: Result<Query<Page>, QueryRejection>,
) -> Result<Json<ListResponse<ProjectReaderDto>>, HttpError> {
    let Query(page) = page.map_err(|_| DomainError::validation("Enter valid pagination."))?;
    let result = state
        .projects
        .list_readers(caller.user_id, project, page.options()?)
        .await?;
    Ok(Json(ListResponse {
        items: result
            .items
            .into_iter()
            .map(|reader| ProjectReaderDto {
                id: reader.id.to_string(),
                read_tasks: reader.read_tasks,
            })
            .collect(),
        total: result.total,
    }))
}

#[utoipa::path(
    put, path = "/api/v1/projects/{projectId}/readers/{readerId}", tag = "projects",
    operation_id = "grantProjectRead",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("readerId" = String, Path, format = "uuid", description = "Recipient's account ID from their own profile")
    ),
    responses(
        (status = 204, description = "Owner grants read-only access to the project summary"),
        (status = 400, description = "Invalid IDs or self-share", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Project or eligible recipient unavailable", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn grant_read(
    State(state): State<AppState>,
    Extension(recipients): Extension<ShareRecipients>,
    caller: Caller,
    ids: ReaderIds,
) -> Result<StatusCode, HttpError> {
    grant(&state, &recipients, caller, ids, false).await
}

#[utoipa::path(
    put, path = "/api/v1/projects/{projectId}/readers/{readerId}/tasks", tag = "projects",
    operation_id = "grantProjectTaskRead",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("readerId" = String, Path, format = "uuid")
    ),
    responses(
        (status = 204, description = "Owner grants access to the project and top-level task summaries"),
        (status = 400, description = "Invalid IDs or self-share", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Project or eligible recipient unavailable", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn grant_tasks(
    State(state): State<AppState>,
    Extension(recipients): Extension<ShareRecipients>,
    caller: Caller,
    ids: ReaderIds,
) -> Result<StatusCode, HttpError> {
    grant(&state, &recipients, caller, ids, true).await
}

async fn grant(
    state: &AppState,
    recipients: &ShareRecipients,
    caller: Caller,
    ids: ReaderIds,
    read_tasks: bool,
) -> Result<StatusCode, HttpError> {
    state
        .projects
        .check_reader(caller.user_id, ids.project_id, ids.reader_id)
        .await?;
    recipients.require_active(ids.reader_id).await?;
    state
        .projects
        .grant_read(caller.user_id, ids.project_id, ids.reader_id, read_tasks)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    delete, path = "/api/v1/projects/{projectId}/readers/{readerId}", tag = "projects",
    operation_id = "revokeProjectRead",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("readerId" = String, Path, format = "uuid")
    ),
    responses(
        (status = 204, description = "Owner revokes access to the project and any shared tasks"),
        (status = 400, description = "Invalid IDs", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Project unavailable", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn revoke_read(
    State(state): State<AppState>,
    caller: Caller,
    ids: ReaderIds,
) -> Result<StatusCode, HttpError> {
    state
        .projects
        .revoke_read(caller.user_id, ids.project_id, ids.reader_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
