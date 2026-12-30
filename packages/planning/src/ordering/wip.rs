use axum::Json;
use axum::extract::{Query, State, rejection::QueryRejection};
use axum::http::{StatusCode, header::ETAG};
use axum::response::IntoResponse;
use jiff::tz::Offset;
use milestones_contracts::{
    ErrorResponse, ListResponse, ReplaceWipLimitsRequest, TaskStatusDto, WipLaneDto, WipStatusDto,
};
use milestones_core::{
    DomainError, DomainResult, MissingWipLimit, TaskStatus, ViewFilter, WipLane, WipLimit,
};
use milestones_middleware::{Caller, HttpError, JsonBody};
use serde::Deserialize;
use utoipa::IntoParams;
use utoipa_axum::{router::OpenApiRouter, routes};

use crate::Planning;
use crate::access::CanView;
use crate::input::{FieldRevision, IfMatch, ViewIds, ViewOptionIds, record_id};
use crate::tasks;

pub(super) fn router() -> OpenApiRouter<Planning> {
    OpenApiRouter::new()
        .routes(routes!(get, replace))
        .routes(routes!(remove_missing))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
struct WipQuery {
    /// Omit to use the saved filter. Empty text includes all live tasks.
    #[param(max_length = 2048)]
    filter: Option<String>,
}

fn lane(input: WipLaneDto) -> DomainResult<WipLane> {
    Ok(match input {
        WipLaneDto::Status { status } => WipLane::Status(tasks::status(status)),
        WipLaneDto::SingleSelect { id } => WipLane::SingleSelect(record_id("id", &id)?),
        WipLaneDto::Iteration { id } => WipLane::Iteration(record_id("id", &id)?),
        WipLaneDto::Unassigned {} => WipLane::Unassigned,
    })
}

fn dto((limit, count): (WipLimit, u64)) -> WipStatusDto {
    let lane = match limit.lane {
        WipLane::Status(status) => WipLaneDto::Status {
            status: match status {
                TaskStatus::Todo => TaskStatusDto::Todo,
                TaskStatus::InProgress => TaskStatusDto::InProgress,
                TaskStatus::Done => TaskStatusDto::Done,
            },
        },
        WipLane::SingleSelect(id) => WipLaneDto::SingleSelect { id: id.to_string() },
        WipLane::Iteration(id) => WipLaneDto::Iteration { id: id.to_string() },
        WipLane::Unassigned => WipLaneDto::Unassigned {},
    };
    WipStatusDto {
        lane,
        max_items: limit.max_items,
        count,
        warning: count > u64::from(limit.max_items),
    }
}

/// Counts live top-level tasks in configured columns across the full filtered Board.
/// Uncapped columns are omitted. A warning appears only when count exceeds the limit.
#[utoipa::path(
    get, path = "/api/v1/projects/{projectId}/views/{viewId}/wip-limits", tag = "views",
    operation_id = "getBoardWipLimits",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"), ("viewId" = String, Path, format = "uuid"), WipQuery),
    responses(
        (status = 200, description = "Configured limits and filtered column counts", body = ListResponse<WipStatusDto>, headers(("ETag" = String))),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "View not found", body = ErrorResponse),
        (status = 422, description = "Board layout required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn get(
    State(state): State<Planning>,
    ids: ViewIds,
    CanView(access): CanView,
    query: Result<Query<WipQuery>, QueryRejection>,
) -> Result<impl IntoResponse, HttpError> {
    let Query(query) =
        query.map_err(|_| DomainError::validation("Use a valid filter parameter."))?;
    let today = Offset::UTC
        .to_datetime(milestones_core::clock::now())
        .date();
    let filter = ViewFilter::parse(query.filter.as_deref(), today, access.actor)?;
    let (revision, rows) = state
        .views
        .wip_status(access.owner, ids.project_id, ids.view_id, filter)
        .await?;
    Ok((
        [(ETAG, format!("\"{revision}\""))],
        Json(ListResponse {
            total: rows.len() as u64,
            items: rows.into_iter().map(dto).collect(),
        }),
    ))
}

/// Replace the configured limits. An empty list clears them all. Limits never block a move.
#[utoipa::path(
    put, path = "/api/v1/projects/{projectId}/views/{viewId}/wip-limits", tag = "views",
    operation_id = "replaceBoardWipLimits",
    security(("bearerAuth" = [])),
    params(("projectId" = String, Path, format = "uuid"), ("viewId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "Current view ETag")),
    request_body = ReplaceWipLimitsRequest,
    responses(
        (status = 204, description = "Limits replaced", headers(("ETag" = String))),
        (status = 400, description = "Invalid lanes, limits or request", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "View or column not found", body = ErrorResponse),
        (status = 412, description = "Stale view revision", body = ErrorResponse),
        (status = 422, description = "View or project does not allow limits", body = ErrorResponse),
        (status = 428, description = "If-Match required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn replace(
    State(state): State<Planning>,
    caller: Caller,
    ids: ViewIds,
    condition: IfMatch,
    JsonBody(input): JsonBody<ReplaceWipLimitsRequest>,
) -> Result<impl IntoResponse, HttpError> {
    let limits = input
        .limits
        .into_iter()
        .map(|item| {
            Ok(WipLimit {
                lane: lane(item.lane)?,
                max_items: item.max_items,
            })
        })
        .collect::<DomainResult<Vec<_>>>()?;
    let revision = state
        .views
        .replace_wip(
            ids.project_id,
            condition.edit(caller.user_id, ids.view_id),
            limits,
        )
        .await?;
    Ok((StatusCode::NO_CONTENT, [(ETAG, format!("\"{revision}\""))]))
}

/// Remove a limit whose single-select option is no longer available on the current Board.
#[utoipa::path(
    delete, path = "/api/v1/projects/{projectId}/views/{viewId}/wip-limits/options/{optionId}", tag = "views",
    operation_id = "removeUnavailableBoardWipLimit",
    security(("bearerAuth" = [])),
    params(
        ("projectId" = String, Path, format = "uuid"),
        ("viewId" = String, Path, format = "uuid"),
        ("optionId" = String, Path, format = "uuid"),
        ("If-Match" = String, Header, description = "Current view ETag"),
        ("X-Field-Revision" = String, Header, description = "Current column field revision"),
    ),
    responses(
        (status = 204, description = "Unavailable limit removed", headers(("ETag" = String))),
        (status = 400, description = "Invalid request", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Account cannot edit the view", body = ErrorResponse),
        (status = 404, description = "View, field or limit not found", body = ErrorResponse),
        (status = 412, description = "Stale view or field revision", body = ErrorResponse),
        (status = 422, description = "The Board or column does not allow this repair", body = ErrorResponse),
        (status = 428, description = "If-Match and X-Field-Revision required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn remove_missing(
    State(state): State<Planning>,
    caller: Caller,
    ids: ViewOptionIds,
    condition: IfMatch,
    FieldRevision(field_revision): FieldRevision,
) -> Result<impl IntoResponse, HttpError> {
    let revision = state
        .views
        .remove_missing_wip(
            ids.view.project_id,
            condition.edit(caller.user_id, ids.view.view_id),
            MissingWipLimit {
                option_id: ids.option_id,
                field_revision,
            },
        )
        .await?;
    Ok((StatusCode::NO_CONTENT, [(ETAG, format!("\"{revision}\""))]))
}
