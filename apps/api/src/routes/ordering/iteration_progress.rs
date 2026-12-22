use axum::{
    Json,
    extract::{Query, State, rejection::QueryRejection},
    response::IntoResponse,
};
use milestones_contracts::{ErrorResponse, IterationProgressDto, ListResponse};
use milestones_core::DomainError;
use milestones_middleware::{HttpError, VIEW_REVISION_HEADER};
use utoipa_axum::{router::OpenApiRouter, routes};

use crate::{
    config::AppState,
    routes::{
        access::CanView,
        input::{Filters, Page, ViewIds},
        iterations,
    },
};

pub(super) fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(get))
}

/// Current assignments, including empty defined iterations. A saved filter or
/// its override applies to both the planned and done counts.
#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}/views/{viewId}/iteration-progress", tag = "views",
    operation_id = "listViewIterationProgress",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"), ("viewId" = String, Path, format = "uuid"), Page, Filters),
    responses(
        (status = 200, description = "Defined iterations and matching task counts", body = ListResponse<IterationProgressDto>, headers(("X-View-Revision" = String))),
        (status = 400, description = "Invalid filter or pagination", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "View not found", body = ErrorResponse),
        (status = 422, description = "Query exceeded the aggregate time budget", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn get(
    State(state): State<AppState>,
    ids: ViewIds,
    CanView(access): CanView,
    query: Result<Query<Filters>, QueryRejection>,
) -> Result<impl IntoResponse, HttpError> {
    let Query(query) =
        query.map_err(|_| DomainError::validation("Enter valid task filters and pagination."))?;
    let (filter, page) = query.resolve(access.actor)?;
    let (revision, progress) = state
        .views
        .iteration_progress(access.owner, ids.project_id, ids.view_id, filter, page)
        .await?;
    let items = progress
        .items
        .into_iter()
        .map(|row| IterationProgressDto {
            field_id: row.field_id.to_string(),
            field_title: row.field_title,
            iteration: iterations::dto(row.iteration),
            planned: row.planned,
            done: row.done,
        })
        .collect();
    Ok((
        [(VIEW_REVISION_HEADER, revision.to_string())],
        Json(ListResponse {
            items,
            total: progress.total,
        }),
    ))
}
