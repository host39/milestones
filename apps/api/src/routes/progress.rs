use axum::Json;
use axum::extract::State;
use milestones_contracts::{
    DetailsResponse, ErrorResponse, ProgressDto, ProjectCountsDto, WeightedProgressDto,
};
use milestones_core::{DomainError, WorkParent};
use milestones_middleware::{Caller, HttpError};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::config::AppState;
use crate::routes::input::{ResourceId, TaskIds};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(project_counts))
        .routes(routes!(project_progress))
        .routes(routes!(weighted_progress))
        .routes(routes!(task_progress))
}

// Counts share the list envelope's number representation. Never round them in JavaScript.
fn count(value: usize) -> Result<u64, DomainError> {
    let value = value as u64;
    if value > 9_007_199_254_740_991 {
        return Err(DomainError::internal(
            "progress.count.overflow",
            "Count exceeds Number.MAX_SAFE_INTEGER",
        ));
    }
    Ok(value)
}

async fn progress(
    state: AppState,
    caller: Caller,
    parent: WorkParent,
) -> Result<Json<DetailsResponse<ProgressDto>>, HttpError> {
    let progress = state.work.progress(caller.user_id, parent).await?;
    Ok(Json(DetailsResponse {
        data: ProgressDto {
            done: count(progress.done)?,
            total: count(progress.total)?,
        },
    }))
}

#[utoipa::path(
    get, path = "/api/v1/goals/{goalId}/project-counts", tag = "goals",
    operation_id = "projectCounts",
    security(("bearerAuth" = [])),
    params(("goalId" = String, Path, format = "uuid")),
    responses(
        (status = 200, description = "Live unarchived projects by status", body = DetailsResponse<ProjectCountsDto>),
        (status = 400, description = "Invalid ID", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Goal not found", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn project_counts(
    State(state): State<AppState>,
    caller: Caller,
    ResourceId(id): ResourceId,
) -> Result<Json<DetailsResponse<ProjectCountsDto>>, HttpError> {
    let counts = state.projects.counts(caller.user_id, id).await?;
    Ok(Json(DetailsResponse {
        data: ProjectCountsDto {
            open: count(counts.open)?,
            in_progress: count(counts.in_progress)?,
            completed: count(counts.completed)?,
        },
    }))
}

#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}/progress", tag = "projects",
    operation_id = "projectProgress",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid")),
    responses(
        (status = 200, description = "Live top-level tasks", body = DetailsResponse<ProgressDto>),
        (status = 400, description = "Invalid ID", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Project not found", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn project_progress(
    State(state): State<AppState>,
    caller: Caller,
    ResourceId(id): ResourceId,
) -> Result<Json<DetailsResponse<ProgressDto>>, HttpError> {
    progress(state, caller, WorkParent::Project(id)).await
}

#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}/weighted-progress", tag = "projects",
    operation_id = "weightedProgress",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid")),
    responses(
        (status = 200, description = "Estimated top-level task progress, or null without positive estimates", body = DetailsResponse<Option<WeightedProgressDto>>),
        (status = 400, description = "Invalid ID", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Project not found", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn weighted_progress(
    State(state): State<AppState>,
    caller: Caller,
    ResourceId(id): ResourceId,
) -> Result<Json<DetailsResponse<Option<WeightedProgressDto>>>, HttpError> {
    let progress = state.projects.weighted_progress(caller.user_id, id).await?;
    Ok(Json(DetailsResponse {
        data: progress.map(|value| WeightedProgressDto {
            done_points: value.done_points(),
            total_points: value.total_points(),
            fraction: value.fraction(),
        }),
    }))
}

#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}/tasks/{taskId}/progress", tag = "tasks",
    operation_id = "taskProgress",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"), ("taskId" = String, Path, format = "uuid")),
    responses(
        (status = 200, description = "Live subtasks", body = DetailsResponse<ProgressDto>),
        (status = 400, description = "Invalid ID", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Task not found", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn task_progress(
    State(state): State<AppState>,
    caller: Caller,
    ids: TaskIds,
) -> Result<Json<DetailsResponse<ProgressDto>>, HttpError> {
    progress(state, caller, ids.into_parent()).await
}

#[cfg(all(test, target_pointer_width = "64"))]
mod tests {
    use super::*;

    #[test]
    fn counts_must_fit_javascript_integers() {
        let limit = 9_007_199_254_740_991;
        assert_eq!(count(limit).expect("safe integer"), limit as u64);
        assert!(count(limit + 1).is_err());
    }
}
