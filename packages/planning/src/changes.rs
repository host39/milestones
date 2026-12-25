use axum::Json;
use axum::extract::{RawQuery, State};
use milestones_contracts::{ChangesDto, DetailsResponse, ErrorResponse};
use milestones_core::DomainError;
use milestones_middleware::{Caller, HttpError};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::Planning;

pub fn router() -> OpenApiRouter<Planning> {
    OpenApiRouter::new().routes(routes!(get))
}

/// Read the signed-in owner's planning cursor before loading data.
/// Refetch when it changes and discard the cursor when switching accounts.
/// Several record changes can belong to a single edit. Shared owners' private edits
/// can move this cursor too, revealing activity without identifying the record.
#[utoipa::path(
    get, path = "/api/v1/changes", tag = "changes",
    operation_id = "getChanges",
    security(("bearerAuth" = [])),
    responses(
        (status = 200, description = "Current cursor, initially zero", body = DetailsResponse<ChangesDto>),
        (status = 400, description = "Unexpected query parameters", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn get(
    State(state): State<Planning>,
    caller: Caller,
    RawQuery(query): RawQuery,
) -> Result<Json<DetailsResponse<ChangesDto>>, HttpError> {
    validate(query)?;
    let cursor = state.changes.cursor(caller.user_id).await?;
    Ok(Json(DetailsResponse {
        data: ChangesDto {
            cursor: cursor.to_string(),
        },
    }))
}

pub fn validate(query: Option<String>) -> Result<(), HttpError> {
    if query.is_some_and(|query| !query.is_empty()) {
        return Err(
            DomainError::validation("Remove query parameters from the cursor request.").into(),
        );
    }
    Ok(())
}
