use axum::Json;
use axum::extract::{Query, State, rejection::QueryRejection};
use axum::http::StatusCode;
use axum::http::header::{ETAG, LOCATION};
use axum::response::IntoResponse;
use jiff::Timestamp;
use milestones_contracts::{
    CreateGoalRequest, DetailsResponse, ErrorResponse, GoalActionDto, GoalActivityDto, GoalDto,
    ListResponse, PatchGoalRequest,
};
use milestones_core::{DomainError, Goal, GoalAction, GoalPatch, Presentation};
use milestones_middleware::{Caller, HttpError, JsonBody};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::config::AppState;
use crate::routes::input::{IfMatch, Page, ResourceId};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list, create))
        .routes(routes!(get, patch, delete))
        .routes(routes!(activity))
}

fn dto(goal: &Goal) -> GoalDto {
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

#[utoipa::path(
    get, path = "/api/v1/goals", tag = "goals",
    operation_id = "listGoals",
    security(("bearerAuth" = [])),
    params(Page),
    responses(
        (status = 200, description = "Live goals ordered by order and ID", body = ListResponse<GoalDto>),
        (status = 400, description = "Invalid pagination", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn list(
    State(state): State<AppState>,
    caller: Caller,
    query: Result<Query<Page>, QueryRejection>,
) -> Result<Json<ListResponse<GoalDto>>, HttpError> {
    let Query(page) =
        query.map_err(|_| DomainError::validation("Use unsigned limit and offset parameters."))?;
    let page = state.goals.list(caller.user_id, page.options()?).await?;
    Ok(Json(ListResponse {
        items: page.items.iter().map(dto).collect(),
        total: page.total,
    }))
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
    State(state): State<AppState>,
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
            Timestamp::now(),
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
    State(state): State<AppState>,
    caller: Caller,
    ResourceId(id): ResourceId,
) -> Result<impl IntoResponse, HttpError> {
    let goal = state.goals.get(caller.user_id, id).await?;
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
    State(state): State<AppState>,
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
    State(state): State<AppState>,
    caller: Caller,
    ResourceId(id): ResourceId,
    condition: IfMatch,
) -> Result<StatusCode, HttpError> {
    let edit = condition.edit(caller.user_id, id);
    state.goals.delete(edit).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    get, path = "/api/v1/goals/{goalId}/activity", tag = "goals",
    operation_id = "listGoalActivity",
    security(("bearerAuth" = [])),
    params(("goalId" = String, Path, format = "uuid"), Page),
    responses(
        (status = 200, description = "Goal changes in ascending revision order, including deletion", body = ListResponse<GoalActivityDto>),
        (status = 400, description = "Invalid ID or pagination", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "Goal not found", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn activity(
    State(state): State<AppState>,
    caller: Caller,
    ResourceId(id): ResourceId,
    query: Result<Query<Page>, QueryRejection>,
) -> Result<Json<ListResponse<GoalActivityDto>>, HttpError> {
    let Query(page) =
        query.map_err(|_| DomainError::validation("Use unsigned limit and offset parameters."))?;
    let page = state
        .goals
        .activity(caller.user_id, id, page.options()?)
        .await?;
    let items = page
        .items
        .into_iter()
        .map(|entry| GoalActivityDto {
            revision: entry.revision.to_string(),
            actor_user_id: entry.user_id.to_string(),
            occurred_at: entry.occurred_at.to_string(),
            action: match entry.action {
                GoalAction::Created => GoalActionDto::Created,
                GoalAction::Updated => GoalActionDto::Updated,
                GoalAction::Deleted => GoalActionDto::Deleted,
            },
            changed_fields: entry
                .changed_fields
                .into_iter()
                .map(str::to_owned)
                .collect(),
        })
        .collect();
    Ok(Json(ListResponse {
        items,
        total: page.total,
    }))
}
