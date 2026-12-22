use axum::Json;
use axum::extract::{DefaultBodyLimit, RawQuery, State};
use milestones_contracts::{DetailsResponse, ErrorResponse, ProjectAssistantPreference};
use milestones_middleware::{Caller, HttpError, JsonBody};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::config::AppState;
use crate::routes::providers::validate;
use milestones_planning::input::ResourceId;

pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(get, put))
        .route_layer(DefaultBodyLimit::max(1024))
}

/// Read the project's Assistant exclusion setting as its owner.
#[utoipa::path(
    get, path = "/api/v1/ai/projects/{projectId}/privacy", tag = "providers", operation_id = "getProjectAssistantPrivacy",
    security(("bearerAuth" = [])), params(("projectId" = String, Path, format = "uuid")),
    responses(
        (status = 200, description = "The project owner's Assistant preference", body = DetailsResponse<ProjectAssistantPreference>),
        (status = 400, description = "Invalid ID or unexpected query", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Project not found", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn get(
    State(state): State<AppState>,
    caller: Caller,
    ResourceId(project): ResourceId,
    RawQuery(query): RawQuery,
) -> Result<Json<DetailsResponse<ProjectAssistantPreference>>, HttpError> {
    validate(query)?;
    let excluded = state
        .planning
        .projects
        .assistant_excluded(caller.user_id, project)
        .await?;
    Ok(Json(DetailsResponse {
        data: ProjectAssistantPreference { excluded },
    }))
}

/// Save the project's Assistant exclusion setting as its owner.
#[utoipa::path(
    put, path = "/api/v1/ai/projects/{projectId}/privacy", tag = "providers", operation_id = "setProjectAssistantPrivacy",
    security(("bearerAuth" = [])), params(("projectId" = String, Path, format = "uuid")),
    request_body = ProjectAssistantPreference,
    responses(
        (status = 200, description = "The saved Assistant preference", body = DetailsResponse<ProjectAssistantPreference>),
        (status = 400, description = "Invalid ID, preference or query", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Project not found", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn put(
    State(state): State<AppState>,
    caller: Caller,
    ResourceId(project): ResourceId,
    RawQuery(query): RawQuery,
    JsonBody(input): JsonBody<ProjectAssistantPreference>,
) -> Result<Json<DetailsResponse<ProjectAssistantPreference>>, HttpError> {
    validate(query)?;
    let excluded = state
        .planning
        .projects
        .set_assistant_excluded(caller.user_id, project, input.excluded)
        .await?;
    Ok(Json(DetailsResponse {
        data: ProjectAssistantPreference { excluded },
    }))
}
