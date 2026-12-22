//! How a goal or project is going, in the words of its owner and editors.

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::{Query, State, rejection::QueryRejection};
use axum::http::StatusCode;
use axum::middleware::from_fn;
use jiff::Timestamp;
use milestones_contracts::{
    DetailsResponse, ErrorResponse, ListResponse, SaveStatusUpdateRequest, SharedKindDto,
    StatusUpdateDto, UpdateStateDto,
};
use milestones_core::{
    DomainError, DomainResult, Schedule, Shared, StatusUpdate, StatusUpdateFields, UpdateState,
};
use milestones_middleware::{Caller, HttpError, JsonBody};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::config::AppState;
use crate::routes::access::{CanEdit, CanView};
use crate::routes::check_expected_owner;
use crate::routes::input::{Page, ResourceId, UpdateId, date};

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(latest))
        .routes(routes!(list_goal, add_goal))
        .routes(routes!(change_goal, delete_goal))
        .routes(routes!(list_project, add_project))
        .routes(routes!(change_project, delete_project))
        .route_layer(from_fn(check_expected_owner))
}

fn fields(input: SaveStatusUpdateRequest) -> DomainResult<StatusUpdateFields> {
    Ok(StatusUpdateFields {
        state: match input.state {
            UpdateStateDto::OnTrack => UpdateState::OnTrack,
            UpdateStateDto::AtRisk => UpdateState::AtRisk,
            UpdateStateDto::OffTrack => UpdateState::OffTrack,
            UpdateStateDto::Complete => UpdateState::Complete,
        },
        note: input.note,
        schedule: Schedule::new(date("start", input.start)?, date("target", input.target)?)?,
    })
}

fn dto(update: StatusUpdate, names: &BTreeMap<Uuid, String>) -> StatusUpdateDto {
    let StatusUpdateFields {
        state,
        note,
        schedule,
    } = update.fields;
    StatusUpdateDto {
        id: update.id.to_string(),
        kind: match update.target {
            Shared::Goal(_) => SharedKindDto::Goal,
            Shared::Project(_) => SharedKindDto::Project,
        },
        item_id: update.target.id().to_string(),
        author_id: update.author.to_string(),
        author_name: names.get(&update.author).cloned(),
        state: match state {
            UpdateState::OnTrack => UpdateStateDto::OnTrack,
            UpdateState::AtRisk => UpdateStateDto::AtRisk,
            UpdateState::OffTrack => UpdateStateDto::OffTrack,
            UpdateState::Complete => UpdateStateDto::Complete,
        },
        note,
        start: schedule.start().map(|date| date.to_string()),
        target: schedule.end().map(|date| date.to_string()),
        created_at: update.created_at.to_string(),
        edited_at: update.edited_at.map(|at| at.to_string()),
    }
}

async fn dtos(
    state: &AppState,
    updates: Vec<StatusUpdate>,
) -> Result<Vec<StatusUpdateDto>, HttpError> {
    let names = state
        .people
        .names(updates.iter().map(|update| update.author))
        .await?;
    Ok(updates
        .into_iter()
        .map(|update| dto(update, &names))
        .collect())
}

/// The newest update of every goal and project the caller can open.
#[utoipa::path(
    get, path = "/api/v1/status-updates", tag = "status-updates",
    operation_id = "listLatestStatusUpdates",
    security(("bearerAuth" = [])),
    responses(
        (status = 200, description = "At most one for each goal or project", body = ListResponse<StatusUpdateDto>),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse)
    )
)]
async fn latest(
    State(state): State<AppState>,
    caller: Caller,
) -> Result<Json<ListResponse<StatusUpdateDto>>, HttpError> {
    let updates = state.status_updates.latest(caller.user_id).await?;
    let items = dtos(&state, updates).await?;
    Ok(Json(ListResponse {
        total: items.len() as u64,
        items,
    }))
}

// Goals and projects share the same routes and differ only in the path.
macro_rules! update_routes {
    ($target:expr, $param:literal, $collection:literal, $item:literal,
     $list:ident, $add:ident, $change:ident, $delete:ident) => {
        /// The history, newest first.
        #[utoipa::path(
            get, path = $collection, tag = "status-updates", security(("bearerAuth" = [])),
            params(($param = String, Path, format = "uuid"), Page),
            responses(
                (status = 200, description = "Newest first", body = ListResponse<StatusUpdateDto>),
                (status = 400, description = "Invalid ID or pagination", body = ErrorResponse),
                (status = 401, description = "Sign in required", body = ErrorResponse),
                (status = 404, description = "Not found", body = ErrorResponse),
                (status = 412, description = "Signed-in account changed", body = ErrorResponse)
            )
        )]
        async fn $list(
            State(state): State<AppState>,
            CanView(access): CanView,
            ResourceId(id): ResourceId,
            page: Result<Query<Page>, QueryRejection>,
        ) -> Result<Json<ListResponse<StatusUpdateDto>>, HttpError> {
            let Query(page) =
                page.map_err(|_| DomainError::validation("Enter valid pagination."))?;
            let found = state
                .status_updates
                .list(access, $target(id), page.options()?)
                .await?;
            Ok(Json(ListResponse {
                items: dtos(&state, found.items).await?,
                total: found.total,
            }))
        }

        /// Adds an update by the caller.
        #[utoipa::path(
            post, path = $collection, tag = "status-updates", security(("bearerAuth" = [])),
            params(($param = String, Path, format = "uuid")),
            request_body = SaveStatusUpdateRequest,
            responses(
                (status = 201, description = "Added", body = DetailsResponse<StatusUpdateDto>),
                (status = 400, description = "Invalid ID or update", body = ErrorResponse),
                (status = 401, description = "Sign in required", body = ErrorResponse),
                (status = 403, description = "The caller can only view it", body = ErrorResponse),
                (status = 404, description = "Not found", body = ErrorResponse),
                (status = 412, description = "Signed-in account changed", body = ErrorResponse),
                (status = 415, description = "JSON required", body = ErrorResponse)
            )
        )]
        async fn $add(
            State(state): State<AppState>,
            CanEdit(access): CanEdit,
            ResourceId(id): ResourceId,
            JsonBody(input): JsonBody<SaveStatusUpdateRequest>,
        ) -> Result<(StatusCode, Json<DetailsResponse<StatusUpdateDto>>), HttpError> {
            let names = state.people.names([access.actor]).await?;
            let update = state
                .status_updates
                .add(access, $target(id), fields(input)?, Timestamp::now())
                .await?;
            let data = dto(update, &names);
            Ok((StatusCode::CREATED, Json(DetailsResponse { data })))
        }

        /// Changes an update of the caller, or anyone's as the owner.
        #[utoipa::path(
            put, path = $item, tag = "status-updates", security(("bearerAuth" = [])),
            params(($param = String, Path, format = "uuid"), ("updateId" = String, Path, format = "uuid")),
            request_body = SaveStatusUpdateRequest,
            responses(
                (status = 204, description = "Changed"),
                (status = 400, description = "Invalid ID or update", body = ErrorResponse),
                (status = 401, description = "Sign in required", body = ErrorResponse),
                (status = 403, description = "Someone else's update", body = ErrorResponse),
                (status = 404, description = "Not found", body = ErrorResponse),
                (status = 412, description = "Signed-in account changed", body = ErrorResponse),
                (status = 415, description = "JSON required", body = ErrorResponse)
            )
        )]
        async fn $change(
            State(state): State<AppState>,
            CanEdit(access): CanEdit,
            ResourceId(id): ResourceId,
            UpdateId(update): UpdateId,
            JsonBody(input): JsonBody<SaveStatusUpdateRequest>,
        ) -> Result<StatusCode, HttpError> {
            state
                .status_updates
                .change(access, $target(id), update, fields(input)?, Timestamp::now())
                .await?;
            Ok(StatusCode::NO_CONTENT)
        }

        /// Deletes an update of the caller, or anyone's as the owner.
        #[utoipa::path(
            delete, path = $item, tag = "status-updates", security(("bearerAuth" = [])),
            params(($param = String, Path, format = "uuid"), ("updateId" = String, Path, format = "uuid")),
            responses(
                (status = 204, description = "Deleted"),
                (status = 400, description = "Invalid ID", body = ErrorResponse),
                (status = 401, description = "Sign in required", body = ErrorResponse),
                (status = 403, description = "Someone else's update", body = ErrorResponse),
                (status = 404, description = "Not found", body = ErrorResponse),
                (status = 412, description = "Signed-in account changed", body = ErrorResponse)
            )
        )]
        async fn $delete(
            State(state): State<AppState>,
            CanEdit(access): CanEdit,
            ResourceId(id): ResourceId,
            UpdateId(update): UpdateId,
        ) -> Result<StatusCode, HttpError> {
            state
                .status_updates
                .delete(access, $target(id), update)
                .await?;
            Ok(StatusCode::NO_CONTENT)
        }
    };
}

update_routes!(
    Shared::Goal,
    "goalId",
    "/api/v1/goals/{goalId}/status-updates",
    "/api/v1/goals/{goalId}/status-updates/{updateId}",
    list_goal,
    add_goal,
    change_goal,
    delete_goal
);

update_routes!(
    Shared::Project,
    "projectId",
    "/api/v1/projects/{projectId}/status-updates",
    "/api/v1/projects/{projectId}/status-updates/{updateId}",
    list_project,
    add_project,
    change_project,
    delete_project
);
