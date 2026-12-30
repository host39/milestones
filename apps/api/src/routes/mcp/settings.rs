//! An account's MCP settings and its log of changes made over MCP.

use axum::Json;
use axum::extract::{Path, Query, State, rejection::QueryRejection};
use axum::http::HeaderMap;
use axum::middleware::from_fn;
use jiff::Timestamp;
use milestones_contracts::{
    DetailsResponse, ErrorResponse, ListResponse, McpActionDto, McpOutcomeDto, McpSettingsDto,
    McpUndoDto,
};
use milestones_core::DomainError;
use milestones_core::domains::mcp::{McpAction, McpGrant, McpOutcome, McpSettings};
use milestones_middleware::{Caller, HttpError, JsonBody};
use milestones_tools::rpc::explain;
use milestones_tools::{CallError, ChangeLog, Services, Toolbox};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::config::AppState;
use crate::hosted::hosted_fault;
use crate::routes::mcp;
use milestones_planning::check_expected_owner;
use milestones_planning::input::{Page, record_id};
use std::sync::Arc;

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .merge(mcp::connections::router())
        .routes(routes!(get, put))
        .routes(routes!(actions))
        .routes(routes!(undo))
        .route_layer(from_fn(check_expected_owner))
}

fn dto(settings: McpSettings) -> McpSettingsDto {
    McpSettingsDto {
        enabled: settings.enabled,
        allow_destructive: settings.allow_destructive,
        project_ids: settings
            .projects
            .map(|ids| ids.iter().map(ToString::to_string).collect()),
    }
}

fn action(action: McpAction) -> McpActionDto {
    McpActionDto {
        id: action.id.to_string(),
        token_id: action.token_id.to_string(),
        record_id: action.record_id.map(|id| id.to_string()),
        tool: action.tool,
        outcome: match action.outcome {
            McpOutcome::Started => McpOutcomeDto::Started,
            McpOutcome::Succeeded => McpOutcomeDto::Succeeded,
            McpOutcome::Failed => McpOutcomeDto::Failed,
        },
        occurred_at: action.occurred_at.to_string(),
        can_undo: action.can_undo,
        undone_at: action.undone_at.map(|at| at.to_string()),
    }
}

/// Read what AI clients can reach. MCP is off until the account turns it on.
#[utoipa::path(
    get, path = "/api/v1/mcp/settings", tag = "mcp", operation_id = "getMcpSettings",
    security(("bearerAuth" = [])),
    responses(
        (status = 200, description = "The account's MCP settings", body = DetailsResponse<McpSettingsDto>),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn get(
    State(state): State<AppState>,
    caller: Caller,
) -> Result<Json<DetailsResponse<McpSettingsDto>>, HttpError> {
    let settings = state.mcp.access.settings(caller.user_id).await?;
    Ok(Json(DetailsResponse {
        data: dto(settings),
    }))
}

/// Pause or resume access, and set the limits for future OAuth connections.
#[utoipa::path(
    put, path = "/api/v1/mcp/settings", tag = "mcp", operation_id = "setMcpSettings",
    security(("bearerAuth" = [])), request_body = McpSettingsDto,
    responses(
        (status = 200, description = "The saved MCP settings", body = DetailsResponse<McpSettingsDto>),
        (status = 400, description = "Invalid settings or unavailable projects", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse),
        (status = 413, description = "Request too large", body = ErrorResponse),
        (status = 415, description = "JSON required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn put(
    State(state): State<AppState>,
    caller: Caller,
    JsonBody(input): JsonBody<McpSettingsDto>,
) -> Result<Json<DetailsResponse<McpSettingsDto>>, HttpError> {
    let projects = input
        .project_ids
        .map(|ids| {
            ids.iter()
                .take(McpSettings::MAX_PROJECTS + 1)
                .map(|id| record_id("projectIds", id))
                .collect::<Result<Vec<_>, _>>()
        })
        .transpose()?;
    let settings = McpSettings::new(input.enabled, input.allow_destructive, projects)?;
    let access = &state.mcp.access;
    access.save_settings(caller.user_id, &settings).await?;
    Ok(Json(DetailsResponse {
        data: dto(settings),
    }))
}

/// List the changes that AI clients made or tried to make, newest first.
#[utoipa::path(
    get, path = "/api/v1/mcp/actions", tag = "mcp", operation_id = "listMcpActions",
    security(("bearerAuth" = [])), params(Page),
    responses(
        (status = 200, description = "Changes made over MCP", body = ListResponse<McpActionDto>),
        (status = 400, description = "Invalid pagination", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 412, description = "Signed-in account changed", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn actions(
    State(state): State<AppState>,
    caller: Caller,
    page: Result<Query<Page>, QueryRejection>,
) -> Result<Json<ListResponse<McpActionDto>>, HttpError> {
    let Query(page) = page.map_err(|_| DomainError::validation("Use a valid limit and offset."))?;
    let access = &state.mcp.access;
    let found = access.actions(caller.user_id, page.options()?).await?;
    Ok(Json(ListResponse {
        total: found.total,
        items: found.items.into_iter().map(action).collect(),
    }))
}

/// Take back a change that an AI client made. This also works while MCP is off.
#[utoipa::path(
    post, path = "/api/v1/mcp/actions/{id}/undo", tag = "mcp", operation_id = "undoMcpAction",
    security(("bearerAuth" = [])), params(("id" = String, Path, format = "uuid")),
    responses(
        (status = 200, description = "The change was taken back", body = DetailsResponse<McpUndoDto>),
        (status = 400, description = "Invalid ID", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse),
        (status = 403, description = "Account pending approval", body = ErrorResponse),
        (status = 404, description = "The record no longer exists", body = ErrorResponse),
        (status = 412, description = "The record changed since, or the signed-in account changed", body = ErrorResponse),
        (status = 422, description = "The change cannot be undone, or already was", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn undo(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<DetailsResponse<McpUndoDto>>, HttpError> {
    let id = record_id("id", &id)?;
    let owner = caller.user_id;
    let mcp = Arc::clone(&state.mcp);
    let hosted = Arc::clone(&state.hosted);
    let write = hosted.owner_write(caller, headers)?;
    hosted
        .run(
            state,
            owner,
            "milestones.mcp.undo",
            write,
            async move |engine| {
                let account = mcp::Caller::new(&mcp, owner, None);
                let grant = McpGrant {
                    projects: engine.owned_projects(),
                    every_project: true,
                    allow_destructive: true,
                };
                let services = Services::from_planning(engine.services(), None);
                let toolbox = Toolbox {
                    services: &services,
                    owner,
                    grant: &grant,
                    writable: true,
                    now: Timestamp::now(),
                    log: &account,
                };
                let undone = match engine
                    .change(async || {
                        let undone = toolbox.undo(id).await;
                        let keep = undone.is_ok();
                        (undone, keep)
                    })
                    .await
                {
                    Ok(undone) => undone.map_err(|error| match error {
                        CallError::Domain(error) => error,
                        error => DomainError::business_rule(explain(&error), "CANNOT_UNDO"),
                    })?,
                    Err(fault) => {
                        account.release(id).await?;
                        return Err(hosted_fault(fault).await);
                    }
                };
                Ok(Json(DetailsResponse {
                    data: McpUndoDto {
                        skipped: undone.skipped,
                    },
                }))
            },
        )
        .await
}
