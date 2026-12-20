use axum::{
    Json,
    extract::{Query, State, rejection::QueryRejection},
    http::{StatusCode, header::ETAG},
    response::IntoResponse,
};
use milestones_contracts::{
    AppendIterationsRequest, DetailsResponse, ErrorResponse, IterationBatchDto,
    IterationCadenceDto, IterationDto, IterationScheduleDto, ListResponse, UpdateIterationRequest,
};
use milestones_core::{DomainError, Iteration, IterationBatch, IterationSchedule};
use milestones_middleware::{Caller, HttpError, JsonBody};
use utoipa_axum::{router::OpenApiRouter, routes};

use crate::config::AppState;
use crate::routes::input::{FieldIds, IfMatch, IterationIds, Page, calendar_date};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list, append))
        .routes(routes!(schedule, set_schedule))
        .routes(routes!(update))
}

pub(super) fn dto(item: Iteration) -> IterationDto {
    IterationDto {
        id: item.id.to_string(),
        ordinal: item.ordinal,
        first_date: item.first_date.to_string(),
        last_date: item.last_date.to_string(),
        duration_days: item.duration_days,
        name: item.name,
    }
}

#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}/fields/{fieldId}/iterations", tag = "fields",
    operation_id = "listFieldIterations",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("fieldId" = String, Path, format = "uuid"), Page
    ),
    responses(
        (status = 200, description = "Calendar cycles ordered by ordinal and the current field ETag", body = ListResponse<IterationDto>, headers(("ETag" = String))),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Project or field not found", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn list(
    State(state): State<AppState>,
    caller: Caller,
    ids: FieldIds,
    query: Result<Query<Page>, QueryRejection>,
) -> Result<impl IntoResponse, HttpError> {
    let Query(page) =
        query.map_err(|_| DomainError::validation("Use unsigned limit and offset parameters."))?;
    let (revision, result) = state
        .fields
        .iterations(
            caller.user_id,
            ids.project_id,
            ids.field_id,
            page.options()?,
        )
        .await?;
    Ok((
        [(ETAG, format!("\"{revision}\""))],
        Json(ListResponse {
            items: result.items.into_iter().map(dto).collect(),
            total: result.total,
        }),
    ))
}

#[utoipa::path(
    post, path = "/api/v1/projects/{projectId}/fields/{fieldId}/iterations", tag = "fields",
    operation_id = "appendFieldIterations",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("fieldId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "Current field ETag")
    ),
    request_body = AppendIterationsRequest,
    responses(
        (status = 201, description = "Appended cycles with inclusive calendar dates and the new field ETag", body = DetailsResponse<IterationBatchDto>, headers(("ETag" = String))),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Project or field not found", body = ErrorResponse),
        (status = 412, description = "Stale field revision", body = ErrorResponse),
        (status = 422, description = "Business rule violation", body = ErrorResponse),
        (status = 428, description = "If-Match required", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn append(
    State(state): State<AppState>,
    caller: Caller,
    ids: FieldIds,
    condition: IfMatch,
    JsonBody(input): JsonBody<AppendIterationsRequest>,
) -> Result<impl IntoResponse, HttpError> {
    let edit = condition.edit(caller.user_id, ids.field_id);
    let batch = IterationBatch {
        first_date: calendar_date("firstDate", &input.first_date)?,
        duration_days: input.duration_days,
        count: input.count,
        break_days: input.break_days.unwrap_or_default(),
    };
    let (revision, items) = state
        .fields
        .append_iterations(ids.project_id, edit, batch)
        .await?;
    let data = IterationBatchDto {
        iterations: items.into_iter().map(dto).collect(),
    };
    Ok((
        StatusCode::CREATED,
        [(ETAG, format!("\"{revision}\""))],
        Json(DetailsResponse { data }),
    ))
}

/// Update the name and inclusive duration without moving this or later starts.
/// A changed end must be today (UTC) or later and before the next cycle.
/// Completed cycles can only be renamed.
#[utoipa::path(
    put, path = "/api/v1/projects/{projectId}/fields/{fieldId}/iterations/{iterationId}", tag = "fields",
    operation_id = "updateFieldIteration",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("fieldId" = String, Path, format = "uuid"),
        ("iterationId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "Current field ETag")
    ),
    request_body = UpdateIterationRequest,
    responses(
        (status = 200, description = "Cycle with the current field ETag. A null name uses its ordinal label.", body = DetailsResponse<IterationDto>, headers(("ETag" = String))),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Project, field or cycle not found", body = ErrorResponse),
        (status = 412, description = "Stale field revision", body = ErrorResponse),
        (status = 422, description = "Business rule violation", body = ErrorResponse),
        (status = 428, description = "If-Match required", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn update(
    State(state): State<AppState>,
    caller: Caller,
    ids: IterationIds,
    condition: IfMatch,
    JsonBody(input): JsonBody<UpdateIterationRequest>,
) -> Result<impl IntoResponse, HttpError> {
    let edit = condition.edit(caller.user_id, ids.field_id);
    let (revision, item) = state
        .fields
        .update_iteration(
            ids.project_id,
            edit,
            ids.iteration_id,
            input.name.as_deref(),
            input.duration_days,
        )
        .await?;
    Ok((
        [(ETAG, format!("\"{revision}\""))],
        Json(DetailsResponse { data: dto(item) }),
    ))
}

fn settings(revision: i64, schedule: Option<IterationSchedule>) -> impl IntoResponse + use<> {
    let data = IterationScheduleDto {
        schedule: schedule.map(|item| IterationCadenceDto {
            duration_days: item.duration_days(),
            break_days: item.break_days(),
        }),
    };
    (
        [(ETAG, format!("\"{revision}\""))],
        Json(DetailsResponse { data }),
    )
}

/// Read the optional schedule and current field revision.
#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}/fields/{fieldId}/iterations/schedule", tag = "fields",
    operation_id = "getIterationSchedule", security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"), ("fieldId" = String, Path, format = "uuid")),
    responses(
        (status = 200, description = "Schedule and field revision", body = DetailsResponse<IterationScheduleDto>, headers(("ETag" = String))),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Project or field not found", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn schedule(
    State(state): State<AppState>,
    caller: Caller,
    ids: FieldIds,
) -> Result<impl IntoResponse, HttpError> {
    let (revision, schedule) = state
        .fields
        .iteration_schedule(caller.user_id, ids.project_id, ids.field_id)
        .await?;
    Ok(settings(revision, schedule))
}

/// Keep one future cycle after the saved calendar using the server's UTC day.
/// Append the first cycle manually. Missed completed cycles are skipped. Setting
/// schedule to null stops generation without removing or changing saved cycles.
#[utoipa::path(
    put, path = "/api/v1/projects/{projectId}/fields/{fieldId}/iterations/schedule", tag = "fields",
    operation_id = "setIterationSchedule", security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"), ("fieldId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "Current field ETag")),
    request_body = IterationScheduleDto,
    responses(
        (status = 200, description = "Schedule and field revision", body = DetailsResponse<IterationScheduleDto>, headers(("ETag" = String))),
        (status = 400, description = "Invalid schedule", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Project or field not found", body = ErrorResponse),
        (status = 412, description = "Stale field revision", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 422, description = "Archived project or empty calendar", body = ErrorResponse),
        (status = 428, description = "If-Match required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn set_schedule(
    State(state): State<AppState>,
    caller: Caller,
    ids: FieldIds,
    condition: IfMatch,
    JsonBody(input): JsonBody<IterationScheduleDto>,
) -> Result<impl IntoResponse, HttpError> {
    let edit = condition.edit(caller.user_id, ids.field_id);
    let schedule = input
        .schedule
        .map(|s| IterationSchedule::new(s.duration_days, s.break_days))
        .transpose()?;
    let revision = state
        .fields
        .set_iteration_schedule(ids.project_id, edit, schedule)
        .await?;
    Ok(settings(revision, schedule))
}
