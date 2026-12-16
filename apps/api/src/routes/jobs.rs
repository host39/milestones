use axum::Json;
use axum::extract::{RawQuery, State};
use milestones_contracts::{ErrorResponse, JobDto, ListResponse};
use milestones_core::DomainError;
use milestones_middleware::HttpError;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::config::AppState;

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(list))
}

/// Inspect installation-wide schedules and the latest attempt. Times are UTC.
#[utoipa::path(
    get, path = "/api/v1/admin/jobs", tag = "jobs",
    operation_id = "listJobs",
    security(("bearerAuth" = [])),
    responses(
        (status = 200, description = "Registered jobs", body = ListResponse<JobDto>),
        (status = 400, description = "Unexpected query parameters", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Administrator required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn list(
    State(state): State<AppState>,
    RawQuery(query): RawQuery,
) -> Result<Json<ListResponse<JobDto>>, HttpError> {
    if query.is_some_and(|query| !query.is_empty()) {
        return Err(
            DomainError::validation("Remove query parameters from the job request.").into(),
        );
    }
    let jobs = state.jobs.list().await?;
    Ok(Json(ListResponse {
        total: jobs.len() as u64,
        items: jobs
            .into_iter()
            .map(|row| JobDto {
                name: row.name,
                cadence_seconds: row.cadence_seconds,
                next_run_at: row.next_run_at,
                last_started_at: row.last_started_at,
                last_finished_at: row.last_finished_at,
                failures: row.failures,
                last_error: row.last_error,
            })
            .collect(),
    }))
}
