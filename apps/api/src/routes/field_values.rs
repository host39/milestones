use axum::{
    Json,
    extract::State,
    http::{StatusCode, header::ETAG},
    response::IntoResponse,
};
use milestones_contracts::{DetailsResponse, ErrorResponse, FieldValueDto};
use milestones_core::FieldValue;
use milestones_middleware::{HttpError, JsonBody};
use utoipa_axum::{router::OpenApiRouter, routes};

use crate::config::AppState;
use crate::routes::access::{CanEdit, CanView};
use crate::routes::input::{FieldRevision, IfMatch, ValueIds, calendar_date, record_id};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(get, put, clear))
}

fn details(revision: i64, value: Option<FieldValue>) -> impl IntoResponse + use<> {
    let data = value.map(|value| match value {
        FieldValue::Iteration(value) => FieldValueDto::Iteration {
            value: value.to_string(),
        },
        FieldValue::SingleSelect(value) => FieldValueDto::SingleSelect {
            value: value.to_string(),
        },
        FieldValue::Text(value) => FieldValueDto::Text { value },
        FieldValue::Number(value) => FieldValueDto::Number { value },
        FieldValue::Date(value) => FieldValueDto::Date {
            value: value.to_string(),
        },
    });
    (
        [(ETAG, format!("\"{revision}\""))],
        Json(DetailsResponse { data }),
    )
}

#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}/tasks/{taskId}/fields/{fieldId}", tag = "fields",
    operation_id = "getTaskFieldValue",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("taskId" = String, Path, format = "uuid"),
        ("fieldId" = String, Path, format = "uuid")
    ),
    responses(
        (status = 200, description = "Task field value, or null when unset", body = DetailsResponse<Option<FieldValueDto>>, headers(("ETag" = String))),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Task or field not found", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn get(
    State(state): State<AppState>,
    ids: ValueIds,
    CanView(access): CanView,
) -> Result<impl IntoResponse, HttpError> {
    let (revision, value) = state
        .fields
        .value(access.owner, ids.project_id, ids.task_id, ids.field_id)
        .await?;
    Ok(details(revision, value))
}

#[utoipa::path(
    put, path = "/api/v1/projects/{projectId}/tasks/{taskId}/fields/{fieldId}", tag = "fields",
    operation_id = "setTaskFieldValue",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("taskId" = String, Path, format = "uuid"),
        ("fieldId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "Current task ETag"),
        ("X-Field-Revision" = String, Header, description = "Current field revision as one unquoted positive decimal integer without leading zeros")
    ),
    request_body = FieldValueDto,
    responses(
        (status = 200, description = "Task field value, or null when unset", body = DetailsResponse<Option<FieldValueDto>>, headers(("ETag" = String))),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Task or field not found", body = ErrorResponse),
        (status = 412, description = "Stale task or field revision", body = ErrorResponse),
        (status = 422, description = "Business rule violation", body = ErrorResponse),
        (status = 428, description = "If-Match and X-Field-Revision required", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn put(
    State(state): State<AppState>,
    ids: ValueIds,
    CanEdit(access): CanEdit,
    condition: IfMatch,
    FieldRevision(field_revision): FieldRevision,
    JsonBody(input): JsonBody<FieldValueDto>,
) -> Result<impl IntoResponse, HttpError> {
    let edit = condition.edit_in(access, ids.task_id);
    let value = match input {
        FieldValueDto::Iteration { value } => FieldValue::Iteration(record_id("value", &value)?),
        FieldValueDto::SingleSelect { value } => {
            FieldValue::SingleSelect(record_id("value", &value)?)
        }
        FieldValueDto::Text { value } => FieldValue::Text(value),
        FieldValueDto::Number { value } => FieldValue::Number(value),
        FieldValueDto::Date { value } => FieldValue::Date(calendar_date("value", &value)?),
    };
    let revision = state
        .fields
        .set_value(
            ids.project_id,
            ids.field_id,
            field_revision,
            edit,
            Some(&value),
        )
        .await?;
    Ok(details(revision, Some(value)))
}

#[utoipa::path(
    delete, path = "/api/v1/projects/{projectId}/tasks/{taskId}/fields/{fieldId}", tag = "fields",
    operation_id = "clearTaskFieldValue",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("taskId" = String, Path, format = "uuid"),
        ("fieldId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "Current task ETag"),
        ("X-Field-Revision" = String, Header, description = "Current field revision as one unquoted positive decimal integer without leading zeros")
    ),
    responses(
        (status = 204, description = "Field cleared", headers(("ETag" = String))),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Task or field not found", body = ErrorResponse),
        (status = 412, description = "Stale task or field revision", body = ErrorResponse),
        (status = 422, description = "Business rule violation", body = ErrorResponse),
        (status = 428, description = "If-Match and X-Field-Revision required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn clear(
    State(state): State<AppState>,
    ids: ValueIds,
    CanEdit(access): CanEdit,
    condition: IfMatch,
    FieldRevision(field_revision): FieldRevision,
) -> Result<impl IntoResponse, HttpError> {
    let edit = condition.edit_in(access, ids.task_id);
    let revision = state
        .fields
        .set_value(ids.project_id, ids.field_id, field_revision, edit, None)
        .await?;
    Ok((StatusCode::NO_CONTENT, [(ETAG, format!("\"{revision}\""))]))
}
