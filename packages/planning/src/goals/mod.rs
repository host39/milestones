use axum::Json;
use axum::extract::{Query, State, rejection::QueryRejection};
use axum::http::StatusCode;
use axum::http::header::{ETAG, LOCATION};
use axum::response::IntoResponse;
use milestones_contracts::{
    CreateGoalRequest, DetailsResponse, ErrorResponse, GoalDto, ListResponse, PatchGoalRequest,
};
use milestones_core::{DomainError, Goal, GoalFilter, GoalPatch, Presentation};
use milestones_middleware::{Caller, HttpError, JsonBody};
use serde::Deserialize;
use utoipa::IntoParams;
use utoipa_axum::router::{OpenApiRouter, UtoipaMethodRouterExt};
use utoipa_axum::routes;

use crate::OWNER_HEADER;
use crate::access::CanView;
use crate::input::{IfMatch, Page, ResourceId};
use crate::{Planning, text_body_limit};

pub fn router() -> OpenApiRouter<Planning> {
    // Both description and icon have the common planning text limit.
    let limit = text_body_limit(2);
    OpenApiRouter::new()
        .routes(routes!(list))
        .routes(routes!(create).map(|method| method.route_layer(limit)))
        .routes(routes!(get, delete))
        .routes(routes!(patch).map(|method| method.route_layer(limit)))
}

pub(super) fn dto(goal: &Goal) -> GoalDto {
    let record = goal.record();
    let fields = goal.presentation();
    GoalDto {
        id: goal.id().to_string(),
        title: goal.title().to_owned(),
        description: fields.description.clone(),
        icon: fields.icon.clone(),
        color: fields.color,
        order: goal.order(),
        revision: record.revision().to_string(),
        created_at: record.created_at().to_string(),
        updated_at: record.updated_at().to_string(),
    }
}

fn details(goal: &Goal) -> impl IntoResponse + use<> {
    let data = dto(goal);
    let etag = format!("\"{}\"", data.revision);
    ([(ETAG, etag)], Json(DetailsResponse { data }))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
struct Filters {
    #[param(ignore)]
    limit: Option<u32>,
    #[param(ignore)]
    offset: Option<u32>,
    /// Match exact, case-sensitive goal titles. Quote spaces and commas.
    /// Use spaces for AND, commas for OR within a field, and a leading minus for NOT.
    #[param(max_length = 2048, example = "goal:\"Launch Plan\"")]
    filter: Option<String>,
}

#[utoipa::path(
    get, path = "/api/v1/goals", tag = "goals",
    operation_id = "listGoals",
    security(("bearerAuth" = [])),
    params(Page, Filters),
    responses(
        (status = 200, description = "Live goals ordered by order and ID", body = ListResponse<GoalDto>,
            headers(("X-Milestones-Owner" = String, description = "Authenticated account UUID for this page"))),
        (status = 400, description = "Invalid filter or pagination", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn list(
    State(state): State<Planning>,
    caller: Caller,
    query: Result<Query<Filters>, QueryRejection>,
) -> Result<impl IntoResponse, HttpError> {
    let Query(filters) =
        query.map_err(|_| DomainError::validation("Enter a valid goal filter and pagination."))?;
    let page = Page {
        limit: filters.limit,
        offset: filters.offset,
    };
    let filter = GoalFilter::parse_at(
        filters.filter.as_deref().unwrap_or_default(),
        milestones_core::clock::now(),
    )
    .map_err(DomainError::from)?;
    let page = state
        .goals
        .list(caller.user_id, &filter, page.options()?)
        .await?;
    Ok((
        [(OWNER_HEADER, caller.user_id.to_string())],
        Json(ListResponse {
            items: page.items.iter().map(dto).collect(),
            total: page.total,
        }),
    ))
}

#[utoipa::path(
    post, path = "/api/v1/goals", tag = "goals",
    operation_id = "createGoal",
    security(("bearerAuth" = [])),
    request_body = CreateGoalRequest,
    responses(
        (status = 201, description = "Goal created", body = DetailsResponse<GoalDto>,
            headers(("Location" = String), ("ETag" = String))),
        (status = 400, description = "Invalid goal", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 422, description = "Business rule violation", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn create(
    State(state): State<Planning>,
    caller: Caller,
    JsonBody(input): JsonBody<CreateGoalRequest>,
) -> Result<impl IntoResponse, HttpError> {
    let presentation = Presentation {
        description: input.description.unwrap_or_default(),
        icon: input.icon.unwrap_or_default(),
        color: input.color,
    };
    let goal = state
        .goals
        .create(
            caller.user_id,
            None,
            milestones_core::clock::now(),
            &input.title,
            presentation,
            input.order.unwrap_or_default(),
        )
        .await?;
    let location = format!("/api/v1/goals/{}", goal.id());
    Ok((StatusCode::CREATED, [(LOCATION, location)], details(&goal)))
}

#[utoipa::path(
    get, path = "/api/v1/goals/{goalId}", tag = "goals",
    operation_id = "getGoal",
    security(("bearerAuth" = [])),
    params(("goalId" = String, Path, format = "uuid")),
    responses(
        (status = 200, description = "Current goal", body = DetailsResponse<GoalDto>, headers(("ETag" = String))),
        (status = 400, description = "Invalid ID", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Goal not found", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn get(
    State(state): State<Planning>,
    ResourceId(id): ResourceId,
    CanView(access): CanView,
) -> Result<impl IntoResponse, HttpError> {
    let goal = state.goals.get(access.owner, id).await?;
    Ok(details(&goal))
}

#[utoipa::path(
    patch, path = "/api/v1/goals/{goalId}", tag = "goals",
    operation_id = "patchGoal",
    security(("bearerAuth" = [])),
    params(
        ("goalId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "One strong quoted revision")
    ),
    request_body = PatchGoalRequest,
    responses(
        (status = 200, description = "Updated goal", body = DetailsResponse<GoalDto>, headers(("ETag" = String))),
        (status = 400, description = "Invalid ID, patch or If-Match", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Goal not found", body = ErrorResponse),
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
    JsonBody(input): JsonBody<PatchGoalRequest>,
) -> Result<impl IntoResponse, HttpError> {
    if input == PatchGoalRequest::default() {
        return Err(DomainError::validation("Provide at least one field to update.").into());
    }
    let patch = GoalPatch {
        title: input.title,
        description: input.description,
        icon: input.icon,
        color: input.color,
        order: input.order,
    };
    let edit = condition.edit(caller.user_id, id);
    let goal = state.goals.update(edit, patch).await?;
    Ok(details(&goal))
}

#[utoipa::path(
    delete, path = "/api/v1/goals/{goalId}", tag = "goals",
    operation_id = "deleteGoal",
    security(("bearerAuth" = [])),
    params(
        ("goalId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "One strong quoted revision")
    ),
    responses(
        (status = 204, description = "Goal deleted"),
        (status = 400, description = "Invalid ID or If-Match", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Goal not found", body = ErrorResponse),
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
    state.goals.delete(edit).await?;
    Ok(StatusCode::NO_CONTENT)
}
