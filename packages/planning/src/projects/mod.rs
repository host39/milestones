mod input;

use axum::Json;
use axum::extract::{Query, State, rejection::QueryRejection};
use axum::http::StatusCode;
use axum::http::header::{ETAG, LOCATION};
use axum::response::IntoResponse;
use milestones_contracts::{
    CopyProjectRequest, CreateProjectRequest, DetailsResponse, ErrorResponse, ListResponse,
    PatchProjectRequest, ProgressDto, ProjectDto, ProjectProgressSampleDto, ProjectStatusDto,
};
use milestones_core::{DomainError, ProjectFilter, ProjectHeader, ProjectStatus};
use milestones_middleware::{Caller, HttpError, JsonBody};
use serde::Deserialize;
use utoipa::IntoParams;
use utoipa_axum::router::{OpenApiRouter, UtoipaMethodRouterExt};
use utoipa_axum::routes;

use crate::OWNER_HEADER;
use crate::access::CanView;
use crate::input::{IfMatch, Page, ProjectId, ResourceId};
use crate::projects::input::{changes, copied, fields, scope};
use crate::views::layout;
use crate::{Planning, text_body_limit};

pub fn router() -> OpenApiRouter<Planning> {
    // Description, icon and readme each have the common planning text limit.
    let limit = text_body_limit(3);
    OpenApiRouter::new()
        .routes(routes!(list))
        .routes(routes!(create).map(|method| method.route_layer(limit)))
        .routes(routes!(get, delete))
        .routes(routes!(patch).map(|method| method.route_layer(limit)))
        .routes(routes!(progress_history))
        .routes(routes!(copy))
}

pub(super) fn dto(project: &ProjectHeader) -> ProjectDto {
    let record = project.record();
    let fields = project.fields();
    ProjectDto {
        id: project.id().to_string(),
        goal_id: project.goal_id().map(|id| id.to_string()),
        title: fields.title.clone(),
        description: fields.presentation.description.clone(),
        icon: fields.presentation.icon.clone(),
        color: fields.presentation.color,
        readme: fields.readme.clone(),
        start: fields.schedule.start().map(|date| date.to_string()),
        end: fields.schedule.end().map(|date| date.to_string()),
        archived: fields.archived,
        status: status_dto(project.status()),
        revision: record.revision().to_string(),
        created_at: record.created_at().to_string(),
        updated_at: record.updated_at().to_string(),
    }
}

pub(super) fn status_dto(status: ProjectStatus) -> ProjectStatusDto {
    match status {
        ProjectStatus::Open => ProjectStatusDto::Open,
        ProjectStatus::InProgress => ProjectStatusDto::InProgress,
        ProjectStatus::Completed => ProjectStatusDto::Completed,
    }
}

fn details(project: &ProjectHeader) -> impl IntoResponse + use<> {
    let data = dto(project);
    let etag = format!("\"{}\"", data.revision);
    ([(ETAG, etag)], Json(DetailsResponse { data }))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Filters {
    #[param(ignore)]
    limit: Option<u32>,
    #[param(ignore)]
    offset: Option<u32>,
    /// Limit to this goal. Cannot be combined with unassigned=true.
    #[param(format = "uuid")]
    goal_id: Option<String>,
    /// Select 1 to 50 distinct comma-separated UUIDv7 goal IDs. Cannot be combined
    /// with goalId or unassigned=true. Inaccessible goals contribute no projects.
    goal_ids: Option<String>,
    /// Only projects without a goal.
    #[serde(default)]
    #[param(default = false)]
    unassigned: bool,
    /// True lists only archived projects. False lists only active projects.
    #[serde(default)]
    #[param(default = false)]
    archived: bool,
    /// Use goal names, has:goal, no:goal, is:open, is:done, status, start or due.
    /// Status values are todo, inprogress and done. Due tests the project's end date.
    /// Dates support comparisons, presence and relative dates using the UTC calendar day.
    /// Goal titles match exactly, including case. Quote spaces and commas in names.
    /// Use spaces for AND, commas for OR within a field, and a leading minus for NOT.
    /// The expression further limits the results selected by goal IDs, unassigned and archived.
    #[param(
        max_length = 2048,
        example = "goal:\"Launch Plan\" is:open due:<=@today+7d"
    )]
    filter: Option<String>,
}

#[utoipa::path(
    get, path = "/api/v1/projects", tag = "projects",
    operation_id = "listProjects",
    security(("bearerAuth" = [])),
    params(Page, Filters),
    responses(
        (status = 200, description = "Live projects ordered by ID", body = ListResponse<ProjectDto>,
            headers(("X-Milestones-Owner" = String, description = "Authenticated account UUID for this page"))),
        (status = 400, description = "Invalid filters or pagination", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn list(
    State(state): State<Planning>,
    caller: Caller,
    query: Result<Query<Filters>, QueryRejection>,
) -> Result<impl IntoResponse, HttpError> {
    let Query(filters) = query
        .map_err(|_| DomainError::validation("Enter valid project filters and pagination."))?;
    let page = Page {
        limit: filters.limit,
        offset: filters.offset,
    };
    let scope = scope(
        filters.goal_id,
        filters.goal_ids.as_deref(),
        filters.unassigned,
    )?;
    let filter = ProjectFilter::parse_at(
        filters.filter.as_deref().unwrap_or_default(),
        milestones_core::clock::now(),
    )
    .map_err(DomainError::from)?;
    let page = state
        .projects
        .list(
            caller.user_id,
            scope,
            filters.archived,
            &filter,
            page.options()?,
        )
        .await?;
    Ok((
        [(OWNER_HEADER, caller.user_id.to_string())],
        Json(ListResponse {
            items: page.items.iter().map(dto).collect(),
            total: page.total,
        }),
    ))
}

#[utoipa::path(
    post, path = "/api/v1/projects", tag = "projects",
    operation_id = "createProject",
    security(("bearerAuth" = [])),
    request_body = CreateProjectRequest,
    responses(
        (status = 201, description = "Project created", body = DetailsResponse<ProjectDto>,
            headers(("Location" = String), ("ETag" = String))),
        (status = 400, description = "Invalid project", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Goal not found", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 422, description = "Business rule violation", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn create(
    State(state): State<Planning>,
    caller: Caller,
    JsonBody(input): JsonBody<CreateProjectRequest>,
) -> Result<impl IntoResponse, HttpError> {
    let first = input.initial_layout.map(layout).unwrap_or_default();
    let (goal_id, fields) = fields(input)?;
    let project = state
        .projects
        .create_with_layout(
            caller.user_id,
            None,
            milestones_core::clock::now(),
            goal_id,
            fields,
            first,
        )
        .await?;
    let location = format!("/api/v1/projects/{}", project.id());
    Ok((
        StatusCode::CREATED,
        [(LOCATION, location)],
        details(&project),
    ))
}

/// Create a project like an existing one of the caller: its description, icon, color, README,
/// custom fields, views and labels, and on request its tasks as new work.
#[utoipa::path(
    post, path = "/api/v1/projects/{projectId}/copy", tag = "projects",
    operation_id = "copyProject",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid")),
    request_body = CopyProjectRequest,
    responses(
        (status = 201, description = "Project created", body = DetailsResponse<ProjectDto>,
            headers(("Location" = String), ("ETag" = String))),
        (status = 400, description = "Invalid ID, title, goal or dates", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Project or goal not found, or not owned by the caller", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 422, description = "Project exceeds the copy limit", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn copy(
    State(state): State<Planning>,
    ResourceId(id): ResourceId,
    caller: Caller,
    JsonBody(input): JsonBody<CopyProjectRequest>,
) -> Result<impl IntoResponse, HttpError> {
    let project = state
        .projects
        .copy(caller.user_id, copied(id, input)?)
        .await?;
    let location = format!("/api/v1/projects/{}", project.id());
    Ok((
        StatusCode::CREATED,
        [(LOCATION, location)],
        details(&project),
    ))
}

#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}", tag = "projects",
    operation_id = "getProject",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid")),
    responses(
        (status = 200, description = "Current project", body = DetailsResponse<ProjectDto>, headers(("ETag" = String))),
        (status = 400, description = "Invalid ID", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Project not found", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn get(
    State(state): State<Planning>,
    ResourceId(id): ResourceId,
    CanView(access): CanView,
) -> Result<impl IntoResponse, HttpError> {
    let project = state.projects.get(access.owner, id).await?;
    Ok(details(&project))
}

#[utoipa::path(
    patch, path = "/api/v1/projects/{projectId}", tag = "projects",
    operation_id = "patchProject",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "One strong quoted revision")
    ),
    request_body = PatchProjectRequest,
    responses(
        (status = 200, description = "Updated project", body = DetailsResponse<ProjectDto>, headers(("ETag" = String))),
        (status = 400, description = "Invalid ID, patch or If-Match", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Project or goal not found", body = ErrorResponse),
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
    caller: Caller,
    ResourceId(id): ResourceId,
    condition: IfMatch,
    JsonBody(input): JsonBody<PatchProjectRequest>,
) -> Result<impl IntoResponse, HttpError> {
    let patch = changes(input)?;
    let edit = condition.edit(caller.user_id, id);
    let project = state.projects.update(edit, patch).await?;
    Ok(details(&project))
}

#[utoipa::path(
    delete, path = "/api/v1/projects/{projectId}", tag = "projects",
    operation_id = "deleteProject",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "One strong quoted revision")
    ),
    responses(
        (status = 204, description = "Project deleted"),
        (status = 400, description = "Invalid ID or If-Match", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Project not found", body = ErrorResponse),
        (status = 412, description = "Stale revision", body = ErrorResponse),
        (status = 422, description = "Business rule violation", body = ErrorResponse),
        (status = 428, description = "If-Match required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn delete(
    State(state): State<Planning>,
    caller: Caller,
    ResourceId(id): ResourceId,
    condition: IfMatch,
) -> Result<StatusCode, HttpError> {
    let edit = condition.edit(caller.user_id, id);
    state.projects.delete(edit).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Daily UTC observations captured by the server. Days without an observation are omitted.
#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}/progress-history", tag = "projects",
    operation_id = "getProjectProgressHistory",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid")),
    responses(
        (status = 200, description = "Up to 366 recorded days, oldest first", body = DetailsResponse<Vec<ProjectProgressSampleDto>>),
        (status = 400, description = "Invalid project ID", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Project not found", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn progress_history(
    State(state): State<Planning>,
    ProjectId(project): ProjectId,
    CanView(access): CanView,
) -> Result<impl IntoResponse, HttpError> {
    let data = state
        .projects
        .progress_history(access.owner, project)
        .await?
        .into_iter()
        .map(|sample| ProjectProgressSampleDto {
            day: sample.day,
            progress: ProgressDto {
                done: sample.done,
                total: sample.total,
            },
        })
        .collect::<Vec<_>>();
    Ok(Json(DetailsResponse { data }))
}
