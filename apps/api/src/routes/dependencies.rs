use axum::Json;
use axum::extract::{Query, State, rejection::QueryRejection};
use axum::http::StatusCode;
use axum::http::header::{ETAG, LOCATION};
use axum::response::IntoResponse;
use jiff::Timestamp;
use milestones_contracts::{
    DependencyDto, DependencyEndpoint, DependencyKind, DependencyPath, DependencyRequest,
    DependencyScheduleWarningDto, DetailsResponse, ErrorResponse, ListResponse,
};
use milestones_core::{
    Dependency, DependencyId, DependencyScope, DomainError, DomainResult, WorkParent, WorkScope,
};
use milestones_middleware::{Caller, HttpError, JsonBody};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::fmt::Hyphenated;

use crate::config::AppState;
use crate::routes::access::CanView;
use crate::routes::input::{IfMatch, Page, ProjectId, ResourceId};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list, create))
        .routes(routes!(list_project_tasks))
        .routes(routes!(schedule_warnings))
        .routes(routes!(get, patch, delete))
}

fn scope(endpoint: &str, path: DependencyPath) -> DomainResult<DependencyScope> {
    let parse = |field: &str, value: String| {
        value
            .parse::<Hyphenated>()
            .map(Hyphenated::into_uuid)
            .map_err(|_| {
                DomainError::validation("Enter a valid ID.")
                    .with_field(format!("{endpoint}.{field}"))
            })
    };
    Ok(match path {
        DependencyPath::Project { project_id } => {
            DependencyScope::Project(parse("projectId", project_id)?)
        }
        DependencyPath::Task {
            project_id,
            task_id,
        } => DependencyScope::Work(WorkScope {
            parent: WorkParent::Project(parse("projectId", project_id)?),
            item_id: parse("taskId", task_id)?,
        }),
        DependencyPath::Subtask {
            project_id,
            task_id,
            subtask_id,
        } => DependencyScope::Work(WorkScope {
            parent: WorkParent::Task {
                project_id: parse("projectId", project_id)?,
                task_id: parse("taskId", task_id)?,
            },
            item_id: parse("subtaskId", subtask_id)?,
        }),
    })
}

fn endpoint(target: DependencyId) -> DependencyEndpoint {
    let (kind, id) = match target {
        DependencyId::Project(id) => (DependencyKind::Project, id),
        DependencyId::Task(id) => (DependencyKind::Task, id),
        DependencyId::Subtask(id) => (DependencyKind::Subtask, id),
    };
    DependencyEndpoint {
        kind,
        id: id.to_string(),
    }
}

fn dto(edge: &Dependency) -> DependencyDto {
    let record = edge.record();
    DependencyDto {
        id: edge.id().to_string(),
        blocker: endpoint(edge.blocker()),
        blocked: endpoint(edge.blocked()),
        revision: record.revision().to_string(),
        created_at: record.created_at().to_string(),
        updated_at: record.updated_at().to_string(),
    }
}

fn details(edge: &Dependency) -> impl IntoResponse + use<> {
    let data = dto(edge);
    let etag = format!("\"{}\"", data.revision);
    ([(ETAG, etag)], Json(DetailsResponse { data }))
}

#[utoipa::path(
    get, path = "/api/v1/dependencies", tag = "dependencies",
    operation_id = "listDependencies",
    security(("bearerAuth" = [])),
    params(Page),
    responses(
        (status = 200, description = "Live dependencies across all your projects, ordered by ID", body = ListResponse<DependencyDto>),
        (status = 400, description = "Invalid pagination", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn list(
    State(state): State<AppState>,
    caller: Caller,
    query: Result<Query<Page>, QueryRejection>,
) -> Result<Json<ListResponse<DependencyDto>>, HttpError> {
    let Query(page) =
        query.map_err(|_| DomainError::validation("Use unsigned limit and offset parameters."))?;
    let page = state
        .dependencies
        .list(caller.user_id, page.options()?)
        .await?;
    Ok(Json(ListResponse {
        items: page.items.iter().map(dto).collect(),
        total: page.total,
    }))
}

#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}/task-dependencies", tag = "dependencies",
    operation_id = "listProjectTaskDependencies",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"), Page),
    responses(
        (status = 200, description = "Live direct dependencies between tasks in the project, ordered by dependency ID", body = ListResponse<DependencyDto>),
        (status = 400, description = "Invalid project ID or pagination", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Project not found", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn list_project_tasks(
    State(state): State<AppState>,
    ProjectId(project_id): ProjectId,
    CanView(access): CanView,
    query: Result<Query<Page>, QueryRejection>,
) -> Result<Json<ListResponse<DependencyDto>>, HttpError> {
    let Query(page) =
        query.map_err(|_| DomainError::validation("Use unsigned limit and offset parameters."))?;
    let page = state
        .dependencies
        .project_task_dependencies(access.owner, project_id, page.options()?)
        .await?;
    Ok(Json(ListResponse {
        items: page.items.iter().map(dto).collect(),
        total: page.total,
    }))
}

/// Lists live direct dependencies whose dependent task or project starts strictly
/// before the prerequisite's scheduled finish. Uses built-in dates only.
/// Equal dates or either date missing do not warn. No transitive dependencies are inferred.
/// Archived projects remain visible while their endpoints are live.
#[utoipa::path(
    get, path = "/api/v1/dependencies/schedule-warnings", tag = "dependencies",
    operation_id = "listDependencyScheduleWarnings",
    security(("bearerAuth" = [])),
    params(Page),
    responses(
        (status = 200, description = "Schedule warnings ordered by dependency ID", body = ListResponse<DependencyScheduleWarningDto>),
        (status = 400, description = "Invalid pagination", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn schedule_warnings(
    State(state): State<AppState>,
    caller: Caller,
    query: Result<Query<Page>, QueryRejection>,
) -> Result<Json<ListResponse<DependencyScheduleWarningDto>>, HttpError> {
    let Query(page) =
        query.map_err(|_| DomainError::validation("Use unsigned limit and offset parameters."))?;
    let page = state
        .dependencies
        .schedule_warnings(caller.user_id, page.options()?)
        .await?;
    Ok(Json(ListResponse {
        total: page.total,
        items: page
            .items
            .iter()
            .map(|warning| DependencyScheduleWarningDto {
                dependency: dto(&warning.dependency),
                blocker_finish: warning.blocker_finish.to_string(),
                blocked_start: warning.blocked_start.to_string(),
            })
            .collect(),
    }))
}

#[utoipa::path(
    post, path = "/api/v1/dependencies", tag = "dependencies",
    operation_id = "createDependency",
    security(("bearerAuth" = [])),
    request_body = DependencyRequest,
    responses(
        (status = 201, description = "Dependency created", body = DetailsResponse<DependencyDto>,
            headers(("Location" = String), ("ETag" = String))),
        (status = 400, description = "Invalid path, duplicate, self dependency or cycle", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Endpoint not found", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 422, description = "Business rule violation", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn create(
    State(state): State<AppState>,
    caller: Caller,
    JsonBody(input): JsonBody<DependencyRequest>,
) -> Result<impl IntoResponse, HttpError> {
    let edge = state
        .dependencies
        .create(
            caller.user_id,
            scope("blocker", input.blocker)?,
            scope("blocked", input.blocked)?,
            None,
            Timestamp::now(),
        )
        .await?;
    let location = format!("/api/v1/dependencies/{}", edge.id());
    Ok((StatusCode::CREATED, [(LOCATION, location)], details(&edge)))
}

#[utoipa::path(
    get, path = "/api/v1/dependencies/{dependencyId}", tag = "dependencies",
    operation_id = "getDependency",
    security(("bearerAuth" = [])),
    params(("dependencyId" = String, Path, format = "uuid")),
    responses(
        (status = 200, description = "Current dependency", body = DetailsResponse<DependencyDto>, headers(("ETag" = String))),
        (status = 400, description = "Invalid ID", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Dependency not found", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn get(
    State(state): State<AppState>,
    caller: Caller,
    ResourceId(id): ResourceId,
) -> Result<impl IntoResponse, HttpError> {
    let dependency = state.dependencies.get(caller.user_id, id).await?;
    Ok(details(&dependency))
}

#[utoipa::path(
    patch, path = "/api/v1/dependencies/{dependencyId}", tag = "dependencies",
    operation_id = "patchDependency",
    security(("bearerAuth" = [])),
    params(
        ("dependencyId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "One strong quoted revision")
    ),
    request_body = DependencyRequest,
    responses(
        (status = 200, description = "Updated dependency", body = DetailsResponse<DependencyDto>, headers(("ETag" = String))),
        (status = 400, description = "Invalid ID, If-Match or dependency graph", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Dependency or endpoint not found", body = ErrorResponse),
        (status = 412, description = "Stale revision", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 422, description = "Business rule violation", body = ErrorResponse),
        (status = 428, description = "If-Match required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn patch(
    State(state): State<AppState>,
    caller: Caller,
    ResourceId(id): ResourceId,
    condition: IfMatch,
    JsonBody(input): JsonBody<DependencyRequest>,
) -> Result<impl IntoResponse, HttpError> {
    let edit = condition.edit(caller.user_id, id);
    let edge = state
        .dependencies
        .update(
            edit,
            scope("blocker", input.blocker)?,
            scope("blocked", input.blocked)?,
        )
        .await?;
    Ok(details(&edge))
}

#[utoipa::path(
    delete, path = "/api/v1/dependencies/{dependencyId}", tag = "dependencies",
    operation_id = "deleteDependency",
    security(("bearerAuth" = [])),
    params(
        ("dependencyId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "One strong quoted revision")
    ),
    responses(
        (status = 204, description = "Dependency deleted"),
        (status = 400, description = "Invalid ID or If-Match", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Dependency not found", body = ErrorResponse),
        (status = 412, description = "Stale revision", body = ErrorResponse),
        (status = 422, description = "Business rule violation", body = ErrorResponse),
        (status = 428, description = "If-Match required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn delete(
    State(state): State<AppState>,
    caller: Caller,
    ResourceId(id): ResourceId,
    condition: IfMatch,
) -> Result<StatusCode, HttpError> {
    let edit = condition.edit(caller.user_id, id);
    state.dependencies.delete(edit).await?;
    Ok(StatusCode::NO_CONTENT)
}
