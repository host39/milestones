pub(super) mod chat;

use axum::Json;
use axum::extract::{RawQuery, State};
use milestones_contracts::{DetailsResponse, ErrorResponse, ProviderDto};
use milestones_middleware::HttpError;
use milestones_planning::assistant::validate;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::config::AppState;

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(settings))
}

/// Public metadata for the operator-configured provider, or null when disabled.
#[utoipa::path(
    get, path = "/api/v1/ai/provider", tag = "providers", operation_id = "getAiProvider",
    security(("bearerAuth" = [])),
    responses(
        (status = 200, description = "Provider metadata when enabled", body = DetailsResponse<Option<ProviderDto>>),
        (status = 400, description = "Unexpected query", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String)))
    )
)]
async fn settings(
    State(state): State<AppState>,
    RawQuery(query): RawQuery,
) -> Result<Json<DetailsResponse<Option<ProviderDto>>>, HttpError> {
    validate(query)?;
    Ok(Json(DetailsResponse {
        data: state.config.provider.as_ref().map(|settings| ProviderDto {
            provider: settings.provider.to_owned(),
            model: settings.model.clone(),
            destination: settings.destination.clone(),
        }),
    }))
}
