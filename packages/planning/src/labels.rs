use axum::Json;
use axum::extract::{Query, State, rejection::QueryRejection};
use axum::http::StatusCode;
use axum::http::header::{ETAG, LOCATION};
use axum::response::IntoResponse;
use milestones_contracts::{
    CreateLabelRequest, DetailsResponse, ErrorResponse, LabelDto, ListResponse, PatchLabelRequest,
};
use milestones_core::{DomainError, Label, LabelFields, LabelPatch, LabelScope, PaginatedResult};
use milestones_middleware::{Caller, HttpError, JsonBody};
use serde::Deserialize;
use utoipa::IntoParams;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::fmt::Hyphenated;

use crate::Planning;
use crate::access::CanView;
use crate::device_text_route;
use crate::input::{IfMatch, Page, ResourceId};

pub fn router(device: bool) -> OpenApiRouter<Planning> {
    OpenApiRouter::new()
        .routes(routes!(list))
        .routes(device_text_route(routes!(create), device, 2))
        .routes(routes!(available))
        .routes(routes!(get, delete))
        .routes(device_text_route(routes!(patch), device, 2))
}

fn dto(label: &Label) -> LabelDto {
    let record = label.record();
    LabelDto {
        id: label.id().to_string(),
        project_id: label.scope().project_id().map(|id| id.to_string()),
        name: label.name().to_owned(),
        description: label.description().to_owned(),
        color: label.color(),
        revision: record.revision().to_string(),
        created_at: record.created_at().to_string(),
        updated_at: record.updated_at().to_string(),
    }
}

fn details(label: &Label) -> impl IntoResponse + use<> {
    let data = dto(label);
    let etag = format!("\"{}\"", data.revision);
    ([(ETAG, etag)], Json(DetailsResponse { data }))
}

fn scope(project_id: Option<String>) -> Result<LabelScope, DomainError> {
    match project_id {
        None => Ok(LabelScope::Shared),
        Some(id) => id
            .parse::<Hyphenated>()
            .map(|id| LabelScope::Project(id.into_uuid()))
            .map_err(|_| {
                DomainError::validation("Enter a valid project ID.").with_field("projectId")
            }),
    }
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Filters {
    #[param(ignore)]
    limit: Option<u32>,
    #[param(ignore)]
    offset: Option<u32>,
    /// Only labels local to this project. Omit to list shared labels.
    #[param(format = "uuid")]
    project_id: Option<String>,
}

fn response(page: PaginatedResult<Label>) -> Json<ListResponse<LabelDto>> {
    Json(ListResponse {
        items: page.items.iter().map(dto).collect(),
        total: page.total,
    })
}

#[utoipa::path(
    get, path = "/api/v1/labels", tag = "labels",
    operation_id = "listLabels",
    security(("bearerAuth" = [])),
    params(Page, Filters),
    responses(
        (status = 200, description = "Labels in one scope ordered by ID", body = ListResponse<LabelDto>),
        (status = 400, description = "Invalid filters or pagination", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Project not found", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn list(
    State(state): State<Planning>,
    caller: Caller,
    query: Result<Query<Filters>, QueryRejection>,
) -> Result<Json<ListResponse<LabelDto>>, HttpError> {
    let Query(filters) =
        query.map_err(|_| DomainError::validation("Enter valid label filters and pagination."))?;
    let page = Page {
        limit: filters.limit,
        offset: filters.offset,
    };
    let page = state
        .labels
        .list(caller.user_id, scope(filters.project_id)?, page.options()?)
        .await?;
    Ok(response(page))
}

#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}/available-labels", tag = "labels",
    operation_id = "listAvailableLabels",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"), Page),
    responses(
        (status = 200, description = "Shared and project labels ordered by ID. Viewers see only labels in use in this project.", body = ListResponse<LabelDto>),
        (status = 400, description = "Invalid ID or pagination", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Project not found", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn available(
    State(state): State<Planning>,
    ResourceId(id): ResourceId,
    CanView(access): CanView,
    query: Result<Query<Page>, QueryRejection>,
) -> Result<Json<ListResponse<LabelDto>>, HttpError> {
    let Query(page) =
        query.map_err(|_| DomainError::validation("Use unsigned limit and offset parameters."))?;
    let page = state
        .labels
        .available(access.owner, id, access.role, page.options()?)
        .await?;
    Ok(response(page))
}

#[utoipa::path(
    post, path = "/api/v1/labels", tag = "labels",
    operation_id = "createLabel",
    security(("bearerAuth" = [])),
    request_body = CreateLabelRequest,
    responses(
        (status = 201, description = "Label created", body = DetailsResponse<LabelDto>,
            headers(("Location" = String), ("ETag" = String))),
        (status = 400, description = "Invalid label", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Project not found", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 422, description = "Business rule violation", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn create(
    State(state): State<Planning>,
    caller: Caller,
    JsonBody(input): JsonBody<CreateLabelRequest>,
) -> Result<impl IntoResponse, HttpError> {
    let fields = LabelFields {
        name: input.name,
        description: input.description.unwrap_or_default(),
        color: input.color,
    };
    let label = state
        .labels
        .create(
            caller.user_id,
            scope(input.project_id)?,
            None,
            milestones_core::clock::now(),
            fields,
        )
        .await?;
    let location = format!("/api/v1/labels/{}", label.id());
    Ok((StatusCode::CREATED, [(LOCATION, location)], details(&label)))
}

#[utoipa::path(
    get, path = "/api/v1/labels/{labelId}", tag = "labels",
    operation_id = "getLabel",
    security(("bearerAuth" = [])),
    params(("labelId" = String, Path, format = "uuid")),
    responses(
        (status = 200, description = "Current label", body = DetailsResponse<LabelDto>, headers(("ETag" = String))),
        (status = 400, description = "Invalid ID", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Label not found", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn get(
    State(state): State<Planning>,
    caller: Caller,
    ResourceId(id): ResourceId,
) -> Result<impl IntoResponse, HttpError> {
    let label = state.labels.get(caller.user_id, id).await?;
    Ok(details(&label))
}

#[utoipa::path(
    patch, path = "/api/v1/labels/{labelId}", tag = "labels",
    operation_id = "patchLabel",
    security(("bearerAuth" = [])),
    params(
        ("labelId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "One strong quoted revision")
    ),
    request_body = PatchLabelRequest,
    responses(
        (status = 200, description = "Updated label", body = DetailsResponse<LabelDto>, headers(("ETag" = String))),
        (status = 400, description = "Invalid ID, patch or If-Match", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Label not found", body = ErrorResponse),
        (status = 412, description = "Stale revision", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 422, description = "Business rule violation", body = ErrorResponse),
        (status = 428, description = "If-Match required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn patch(
    State(state): State<Planning>,
    caller: Caller,
    ResourceId(id): ResourceId,
    condition: IfMatch,
    JsonBody(input): JsonBody<PatchLabelRequest>,
) -> Result<impl IntoResponse, HttpError> {
    if input == PatchLabelRequest::default() {
        return Err(DomainError::validation("Provide at least one field to update.").into());
    }
    let patch = LabelPatch {
        name: input.name,
        description: input.description,
        color: input.color,
    };
    let edit = condition.edit(caller.user_id, id);
    let label = state.labels.update(edit, patch).await?;
    Ok(details(&label))
}

#[utoipa::path(
    delete, path = "/api/v1/labels/{labelId}", tag = "labels",
    operation_id = "deleteLabel",
    security(("bearerAuth" = [])),
    params(
        ("labelId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "One strong quoted revision")
    ),
    responses(
        (status = 204, description = "Label deleted"),
        (status = 400, description = "Invalid ID or If-Match", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Label not found", body = ErrorResponse),
        (status = 412, description = "Stale revision", body = ErrorResponse),
        (status = 422, description = "Business rule violation", body = ErrorResponse),
        (status = 428, description = "If-Match required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn delete(
    State(state): State<Planning>,
    caller: Caller,
    ResourceId(id): ResourceId,
    condition: IfMatch,
) -> Result<StatusCode, HttpError> {
    let edit = condition.edit(caller.user_id, id);
    state.labels.delete(edit).await?;
    Ok(StatusCode::NO_CONTENT)
}
