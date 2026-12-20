use axum::extract::{Query, State, rejection::QueryRejection};
use axum::http::{StatusCode, header::ETAG};
use axum::middleware::from_fn;
use axum::response::IntoResponse;
use axum::{Extension, Json};
use jiff::Timestamp;
use milestones_contracts::{
    DetailsResponse, ErrorResponse, ListResponse, PatchSharedTaskRequest, ProjectReaderDto,
    SharedProjectDto, SharedTaskDto,
};
use milestones_core::{
    DomainError, ProjectGrant, SharedProject, SharedTask, SharedTaskChange, SharedTaskEdit,
    VersionedSharedTask,
};
use milestones_middleware::JsonBody;
use milestones_middleware::{Caller, HttpError, ShareRecipients};
use rsauth::RsAuth;
use serde::Deserialize;
use utoipa::IntoParams;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::config::AppState;
use crate::routes::check_expected_owner;
use crate::routes::input::{IfMatch, Page, ReaderIds, ResourceId, TaskIds};
use crate::routes::projects::status_dto;
use crate::routes::tasks::{priority, priority_dto, status, status_dto as task_status};

pub fn router(auth: &RsAuth) -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_shared))
        .routes(routes!(shared))
        .routes(routes!(shared_tasks))
        .routes(routes!(shared_task, patch_shared_task))
        .routes(routes!(list_readers))
        .routes(routes!(grant_read, revoke_read))
        .routes(routes!(grant_tasks))
        .routes(routes!(grant_write))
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

fn task(item: SharedTask, assignee_name: Option<String>) -> SharedTaskDto {
    SharedTaskDto {
        id: item.id.to_string(),
        title: item.title,
        status: task_status(item.status),
        priority: priority_dto(item.priority),
        start: item.schedule.start().map(|day| day.to_string()),
        end: item.schedule.end().map(|day| day.to_string()),
        assignee_name,
    }
}

fn task_reply(item: VersionedSharedTask) -> impl IntoResponse {
    (
        [(ETAG, format!("\"{}\"", item.revision))],
        Json(DetailsResponse {
            data: task(item.task, None),
        }),
    )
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

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SharedTaskPage {
    #[param(minimum = 1, maximum = 100)]
    limit: Option<u32>,
    offset: Option<u32>,
    include_assignees: Option<bool>,
}

#[utoipa::path(
    get, path = "/api/v1/shared-projects/{projectId}/tasks", tag = "projects",
    operation_id = "listSharedProjectTasks",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"), SharedTaskPage),
    responses(
        (status = 200, description = "Top-level task summaries shared with the caller", body = ListResponse<SharedTaskDto>, headers(("X-Milestones-Shared-Write" = String))),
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
    Extension(members): Extension<ShareRecipients>,
    caller: Caller,
    ResourceId(project): ResourceId,
    page: Result<Query<SharedTaskPage>, QueryRejection>,
) -> Result<impl IntoResponse, HttpError> {
    let Query(page) = page.map_err(|_| DomainError::validation("Enter valid pagination."))?;
    let options = Page {
        limit: page.limit,
        offset: page.offset,
    }
    .options()?;
    let (result, can_edit) = state
        .projects
        .list_shared_tasks(caller.user_id, project, options)
        .await?;
    let names = if page.include_assignees == Some(true) {
        let mut ids = result
            .items
            .iter()
            .filter_map(|item| item.assignee)
            .collect::<Vec<_>>();
        ids.sort_unstable();
        ids.dedup();
        members.active_member_names(&ids).await?
    } else {
        Default::default()
    };
    Ok((
        [(
            "x-milestones-shared-write",
            if can_edit { "1" } else { "0" },
        )],
        Json(ListResponse {
            items: result
                .items
                .into_iter()
                .map(|item| {
                    let name = item.assignee.and_then(|id| names.get(&id)).cloned();
                    task(item, name)
                })
                .collect(),
            total: result.total,
        }),
    ))
}

#[utoipa::path(
    get, path = "/api/v1/shared-projects/{projectId}/tasks/{taskId}", tag = "projects",
    operation_id = "getSharedTaskForEditing",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("taskId" = String, Path, format = "uuid")
    ),
    responses(
        (status = 200, description = "Task values for a project writer", body = DetailsResponse<SharedTaskDto>, headers(("ETag" = String))),
        (status = 400, description = "Invalid IDs", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Task unavailable or write access missing", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn shared_task(
    State(state): State<AppState>,
    caller: Caller,
    ids: TaskIds,
) -> Result<impl IntoResponse, HttpError> {
    let item = state
        .projects
        .shared_task_for_editing(caller.user_id, ids.project_id, ids.task_id)
        .await?;
    Ok(task_reply(item))
}

#[utoipa::path(
    patch, path = "/api/v1/shared-projects/{projectId}/tasks/{taskId}", tag = "projects",
    operation_id = "patchSharedTask",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("taskId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "Current task ETag")
    ),
    request_body = PatchSharedTaskRequest,
    responses(
        (status = 200, description = "Task status and priority after the change", body = DetailsResponse<SharedTaskDto>, headers(("ETag" = String))),
        (status = 400, description = "Invalid IDs, patch or If-Match", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Task unavailable or write access missing", body = ErrorResponse),
        (status = 412, description = "Stale revision or signed-in account changed", body = ErrorResponse),
        (status = 422, description = "Business rule violation", body = ErrorResponse),
        (status = 428, description = "If-Match required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn patch_shared_task(
    State(state): State<AppState>,
    caller: Caller,
    ids: TaskIds,
    condition: IfMatch,
    JsonBody(input): JsonBody<PatchSharedTaskRequest>,
) -> Result<impl IntoResponse, HttpError> {
    let edit = SharedTaskEdit {
        actor: caller.user_id,
        project: ids.project_id,
        task: ids.task_id,
        expected_revision: condition.revision(),
        at: Timestamp::now(),
    };
    let change = SharedTaskChange {
        status: input.status.map(status),
        priority: input.priority.map(priority),
    };
    Ok(task_reply(
        state.work.update_shared_task(edit, change).await?,
    ))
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
                write_tasks: reader.write_tasks,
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
    grant(&state, &recipients, caller, ids, ProjectGrant::Summary).await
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
    grant(&state, &recipients, caller, ids, ProjectGrant::ReadTasks).await
}

#[utoipa::path(
    put, path = "/api/v1/projects/{projectId}/readers/{readerId}/write", tag = "projects",
    operation_id = "grantProjectTaskWrite",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("readerId" = String, Path, format = "uuid")
    ),
    responses(
        (status = 204, description = "Owner grants permission to edit top-level task status and priority"),
        (status = 400, description = "Invalid IDs or self-share", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Project or eligible recipient unavailable", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn grant_write(
    State(state): State<AppState>,
    Extension(recipients): Extension<ShareRecipients>,
    caller: Caller,
    ids: ReaderIds,
) -> Result<StatusCode, HttpError> {
    grant(&state, &recipients, caller, ids, ProjectGrant::WriteTasks).await
}

async fn grant(
    state: &AppState,
    recipients: &ShareRecipients,
    caller: Caller,
    ids: ReaderIds,
    scope: ProjectGrant,
) -> Result<StatusCode, HttpError> {
    state
        .projects
        .check_reader(caller.user_id, ids.project_id, ids.reader_id)
        .await?;
    recipients.require_active(ids.reader_id).await?;
    state
        .projects
        .grant_read(caller.user_id, ids.project_id, ids.reader_id, scope)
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
