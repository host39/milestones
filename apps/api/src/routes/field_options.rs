use axum::{Json, extract::State, http::header::ETAG, response::IntoResponse};
use milestones_contracts::{
    DetailsResponse, ErrorResponse, FieldOptionDto, FieldOptionsDto, ReplaceFieldOptionsRequest,
};
use milestones_core::{DomainResult, FieldOption, OptionInput};
use milestones_middleware::{Caller, HttpError, JsonBody};
use utoipa_axum::{router::OpenApiRouter, routes};

use crate::config::AppState;
use crate::routes::access::CanView;
use crate::routes::input::{FieldIds, IfMatch, record_id};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(get, put))
}

pub(super) fn dto(option: FieldOption) -> FieldOptionDto {
    FieldOptionDto {
        id: option.id.to_string(),
        name: option.name,
        color: option.color,
        description: option.description,
    }
}

fn details((revision, options): (i64, Vec<FieldOption>)) -> impl IntoResponse + use<> {
    (
        [(ETAG, format!("\"{revision}\""))],
        Json(DetailsResponse {
            data: FieldOptionsDto {
                options: options.into_iter().map(dto).collect(),
            },
        }),
    )
}

#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}/fields/{fieldId}/options", tag = "fields",
    operation_id = "getFieldOptions",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("fieldId" = String, Path, format = "uuid")
    ),
    responses(
        (status = 200, description = "Ordered single-select choices and field ETag", body = DetailsResponse<FieldOptionsDto>, headers(("ETag" = String))),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Project or field not found", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn get(
    State(state): State<AppState>,
    ids: FieldIds,
    CanView(access): CanView,
) -> Result<impl IntoResponse, HttpError> {
    Ok(details(
        state
            .fields
            .options(access.owner, ids.project_id, ids.field_id)
            .await?,
    ))
}

#[utoipa::path(
    put, path = "/api/v1/projects/{projectId}/fields/{fieldId}/options", tag = "fields",
    operation_id = "replaceFieldOptions",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("fieldId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "Current field ETag")
    ),
    request_body = ReplaceFieldOptionsRequest,
    responses(
        (status = 200, description = "Ordered single-select choices and field ETag", body = DetailsResponse<FieldOptionsDto>, headers(("ETag" = String))),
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
async fn put(
    State(state): State<AppState>,
    caller: Caller,
    ids: FieldIds,
    condition: IfMatch,
    JsonBody(input): JsonBody<ReplaceFieldOptionsRequest>,
) -> Result<impl IntoResponse, HttpError> {
    let edit = condition.edit(caller.user_id, ids.field_id);
    let options = input
        .options
        .into_iter()
        .map(|item| {
            Ok(OptionInput {
                id: item
                    .id
                    .as_deref()
                    .map(|value| record_id("id", value))
                    .transpose()?,
                name: item.name,
                color: item.color,
                description: item.description,
            })
        })
        .collect::<DomainResult<Vec<_>>>()?;
    Ok(details(
        state
            .fields
            .replace_options(ids.project_id, edit, options)
            .await?,
    ))
}
