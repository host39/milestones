use axum::Json;
use axum::extract::{DefaultBodyLimit, Query, State, rejection::QueryRejection};
use axum::http::StatusCode;
use axum::http::header::{ETAG, LOCATION};
use axum::response::IntoResponse;
use milestones_contracts::{
    ConvertFieldRequest, CreateFieldRequest, DeleteFieldRequest, DetailsResponse, ErrorResponse,
    FieldDto, FieldImpactDto, FieldTypeDto, ListResponse, PatchFieldRequest, TaskTargetDto,
};
use milestones_core::{DomainError, FieldChange, FieldPatch, FieldType, NewField, ProjectField};
use milestones_middleware::{Caller, HttpError, JsonBody};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::config::AppState;
use crate::routes::access::CanView;
use crate::routes::input::{FieldIds, IfMatch, Page, ProjectId, task_targets};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list, create))
        .routes(routes!(get, patch, delete))
        .routes(routes!(impact))
        // 1,024 compact UUID and 19-digit revision pairs can take 80,929 bytes.
        .merge(
            OpenApiRouter::new()
                .routes(routes!(convert))
                .route_layer(DefaultBodyLimit::max(80 * 1024)),
        )
}

pub(crate) fn dto(field: &ProjectField) -> FieldDto {
    let record = field.record();
    FieldDto {
        id: field.id().to_string(),
        project_id: field.project_id().to_string(),
        title: field.title().to_owned(),
        field_type: match field.field_type() {
            FieldType::Text => FieldTypeDto::Text,
            FieldType::Number => FieldTypeDto::Number,
            FieldType::Iteration => FieldTypeDto::Iteration,
            FieldType::SingleSelect => FieldTypeDto::SingleSelect,
            FieldType::Date => FieldTypeDto::Date,
        },
        unit: field.unit().map(str::to_owned),
        order: field.order(),
        revision: record.revision().to_string(),
        created_at: record.created_at().to_string(),
        updated_at: record.updated_at().to_string(),
    }
}

fn details(field: &ProjectField) -> impl IntoResponse + use<> {
    let data = dto(field);
    let etag = format!("\"{}\"", data.revision);
    ([(ETAG, etag)], Json(DetailsResponse { data }))
}

#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}/fields", tag = "fields",
    operation_id = "listFields",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"), Page),
    responses(
        (status = 200, description = "Live fields ordered by order and ID", body = ListResponse<FieldDto>),
        (status = 400, description = "Invalid project ID or pagination", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Project not found", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn list(
    State(state): State<AppState>,
    ProjectId(project_id): ProjectId,
    CanView(access): CanView,
    query: Result<Query<Page>, QueryRejection>,
) -> Result<Json<ListResponse<FieldDto>>, HttpError> {
    let Query(page) =
        query.map_err(|_| DomainError::validation("Use unsigned limit and offset parameters."))?;
    let page = state
        .fields
        .list(access.owner, project_id, page.options()?)
        .await?;
    Ok(Json(ListResponse {
        items: page.items.iter().map(dto).collect(),
        total: page.total,
    }))
}

#[utoipa::path(
    post, path = "/api/v1/projects/{projectId}/fields", tag = "fields",
    operation_id = "createField",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "Current project ETag")
    ),
    request_body = CreateFieldRequest,
    responses(
        (status = 201, description = "Field created", body = DetailsResponse<FieldDto>,
            headers(("Location" = String), ("ETag" = String))),
        (status = 400, description = "Invalid project ID, field or If-Match", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Project not found", body = ErrorResponse),
        (status = 412, description = "Stale project revision", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 422, description = "Business rule violation", body = ErrorResponse),
        (status = 428, description = "If-Match required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn create(
    State(state): State<AppState>,
    caller: Caller,
    ProjectId(project_id): ProjectId,
    condition: IfMatch,
    JsonBody(input): JsonBody<CreateFieldRequest>,
) -> Result<impl IntoResponse, HttpError> {
    let edit = condition.edit(caller.user_id, project_id);
    let field = state
        .fields
        .create(
            edit,
            NewField {
                title: input.title,
                field_type: match input.field_type {
                    FieldTypeDto::Text => FieldType::Text,
                    FieldTypeDto::Number => FieldType::Number,
                    FieldTypeDto::Iteration => FieldType::Iteration,
                    FieldTypeDto::SingleSelect => FieldType::SingleSelect,
                    FieldTypeDto::Date => FieldType::Date,
                },
                unit: input.unit,
                order: input.order,
            },
        )
        .await?;
    let location = format!("/api/v1/projects/{project_id}/fields/{}", field.id());
    Ok((StatusCode::CREATED, [(LOCATION, location)], details(&field)))
}

#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}/fields/{fieldId}", tag = "fields",
    operation_id = "getField",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"),
        ("fieldId" = String, Path, format = "uuid")),
    responses(
        (status = 200, description = "Current field", body = DetailsResponse<FieldDto>, headers(("ETag" = String))),
        (status = 400, description = "Invalid ID", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Field not found", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn get(
    State(state): State<AppState>,
    ids: FieldIds,
    CanView(access): CanView,
) -> Result<impl IntoResponse, HttpError> {
    let field = state
        .fields
        .get(access.owner, ids.project_id, ids.field_id)
        .await?;
    Ok(details(&field))
}

const MAX_TASK_COUNT: u64 = (1 << 53) - 1;

#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}/fields/{fieldId}/impact", tag = "fields",
    operation_id = "getFieldImpact",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"),
        ("fieldId" = String, Path, format = "uuid")),
    responses(
        (status = 200, description = "Live task count. Conversion targets are null for non-text fields or over 1,024 stored values including deleted tasks.",
            body = DetailsResponse<FieldImpactDto>, headers(("ETag" = String, description = "Current field ETag"))),
        (status = 400, description = "Invalid ID", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Field not found", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn impact(
    State(state): State<AppState>,
    caller: Caller,
    ids: FieldIds,
) -> Result<impl IntoResponse, HttpError> {
    let impact = state
        .fields
        .impact(caller.user_id, ids.project_id, ids.field_id)
        .await?;
    if impact.task_count > MAX_TASK_COUNT {
        return Err(DomainError::internal(
            "fields.count.overflow",
            "Count exceeds Number.MAX_SAFE_INTEGER",
        )
        .into());
    }
    let data = FieldImpactDto {
        task_count: impact.task_count,
        conversion_tasks: impact.conversion_tasks.map(|tasks| {
            tasks
                .into_iter()
                .map(|(id, revision)| TaskTargetDto {
                    id: id.to_string(),
                    revision: revision.to_string(),
                })
                .collect()
        }),
    };
    Ok((
        [(ETAG, format!("\"{}\"", impact.revision))],
        Json(DetailsResponse { data }),
    ))
}

#[utoipa::path(
    patch, path = "/api/v1/projects/{projectId}/fields/{fieldId}", tag = "fields",
    operation_id = "patchField",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("fieldId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "Current field ETag")
    ),
    request_body = PatchFieldRequest,
    responses(
        (status = 200, description = "Updated field", body = DetailsResponse<FieldDto>, headers(("ETag" = String))),
        (status = 400, description = "Invalid ID, patch or If-Match", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Field not found", body = ErrorResponse),
        (status = 412, description = "Stale revision", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 422, description = "Business rule violation", body = ErrorResponse),
        (status = 428, description = "If-Match required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn patch(
    State(state): State<AppState>,
    caller: Caller,
    ids: FieldIds,
    condition: IfMatch,
    JsonBody(input): JsonBody<PatchFieldRequest>,
) -> Result<impl IntoResponse, HttpError> {
    if input == PatchFieldRequest::default() {
        return Err(DomainError::validation("Provide at least one field to update.").into());
    }
    let edit = condition.edit(caller.user_id, ids.field_id);
    let patch = FieldPatch {
        title: input.title,
        unit: input.unit,
        order: input.order,
    };
    let field = state
        .fields
        .change(ids.project_id, edit, FieldChange::Update(patch))
        .await?;
    Ok(details(&field))
}

#[utoipa::path(
    delete, path = "/api/v1/projects/{projectId}/fields/{fieldId}", tag = "fields",
    operation_id = "deleteField",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("fieldId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "Current field ETag")
    ),
    request_body = DeleteFieldRequest,
    responses(
        (status = 204, description = "Field deleted"),
        (status = 400, description = "Invalid ID, task count or If-Match", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Field not found", body = ErrorResponse),
        (status = 412, description = "Stale field revision or task count", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 422, description = "Business rule violation", body = ErrorResponse),
        (status = 428, description = "If-Match required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn delete(
    State(state): State<AppState>,
    caller: Caller,
    ids: FieldIds,
    condition: IfMatch,
    JsonBody(input): JsonBody<DeleteFieldRequest>,
) -> Result<StatusCode, HttpError> {
    let task_count = input.task_count;
    if task_count > MAX_TASK_COUNT {
        return Err(DomainError::validation("Enter a safe integer task count.")
            .with_field("taskCount")
            .into());
    }
    let edit = condition.edit(caller.user_id, ids.field_id);
    state
        .fields
        .change(ids.project_id, edit, FieldChange::Delete { task_count })
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post, path = "/api/v1/projects/{projectId}/fields/{fieldId}/convert", tag = "fields",
    operation_id = "convertField",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("fieldId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "Current field ETag")
    ),
    request_body = ConvertFieldRequest,
    responses(
        (status = 200, description = "Converted field or unchanged single-select field", body = DetailsResponse<FieldDto>, headers(("ETag" = String))),
        (status = 400, description = "Invalid IDs, request or unrepresentable text", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Field not found", body = ErrorResponse),
        (status = 412, description = "Field or task values changed since inspection", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 422, description = "Business rule violation", body = ErrorResponse),
        (status = 428, description = "If-Match required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn convert(
    State(state): State<AppState>,
    caller: Caller,
    ids: FieldIds,
    condition: IfMatch,
    JsonBody(input): JsonBody<ConvertFieldRequest>,
) -> Result<impl IntoResponse, HttpError> {
    let ConvertFieldRequest::SingleSelect { tasks } = input;
    let edit = condition.edit(caller.user_id, ids.field_id);
    let field = state
        .fields
        .convert_text(ids.project_id, edit, task_targets(tasks)?)
        .await?;
    Ok(details(&field))
}
