use axum::{
    Json,
    extract::{Query, State, rejection::QueryRejection},
};
use milestones_contracts::{
    AuditEntryDto, AuditEventDto, AuditOutcomeDto, ErrorResponse, ListResponse,
};
use milestones_core::{DomainError, DomainResult};
use milestones_database::repositories::AuditEntry;
use milestones_middleware::HttpError;
use serde::Deserialize;
use utoipa::IntoParams;
use utoipa_axum::{router::OpenApiRouter, routes};

use crate::config::AppState;
use milestones_planning::input::Page;

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(list))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Filter {
    event_type: Option<AuditEventDto>,
    #[param(ignore)]
    limit: Option<u32>,
    #[param(ignore)]
    offset: Option<u32>,
}

fn entry(row: AuditEntry) -> DomainResult<AuditEntryDto> {
    let event_type = match row.event_type.as_str() {
        "backup.export.requested" => AuditEventDto::ExportRequested,
        "backup.export" => AuditEventDto::Export,
        "backup.restore" => AuditEventDto::Restore,
        _ => {
            return Err(DomainError::internal(
                "api.audit.event.invalid",
                "Unknown event",
            ));
        }
    };
    let outcome = match row.outcome.as_str() {
        "accepted" => AuditOutcomeDto::Accepted,
        "succeeded" => AuditOutcomeDto::Succeeded,
        "failed" => AuditOutcomeDto::Failed,
        _ => {
            return Err(DomainError::internal(
                "api.audit.outcome.invalid",
                "Unknown outcome",
            ));
        }
    };
    Ok(AuditEntryDto {
        actor_id: row.actor_id.to_string(),
        occurred_at: row.occurred_at,
        event_type,
        outcome,
        peer_address: row.peer_address,
    })
}

/// Administrator-only security events, newest first. Peer addresses may identify a direct proxy.
#[utoipa::path(
    get, path = "/api/v1/admin/audit", tag = "audit",
    operation_id = "listSecurityAudit",
    security(("bearerAuth" = [])),
    params(Page, Filter),
    responses(
        (status = 200, description = "Security events", body = ListResponse<AuditEntryDto>),
        (status = 400, description = "Invalid filter or pagination", body = ErrorResponse),
        (status = 401, description = "Sign in required", body = ErrorResponse, headers(("WWW-Authenticate" = String))),
        (status = 403, description = "Administrator required", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
async fn list(
    State(state): State<AppState>,
    query: Result<Query<Filter>, QueryRejection>,
) -> Result<Json<ListResponse<AuditEntryDto>>, HttpError> {
    let Query(filter) =
        query.map_err(|_| DomainError::validation("Use a valid event type, limit and offset."))?;
    let event = filter.event_type.map(|event| match event {
        AuditEventDto::ExportRequested => "backup.export.requested",
        AuditEventDto::Export => "backup.export",
        AuditEventDto::Restore => "backup.restore",
    });
    let page = Page {
        limit: filter.limit,
        offset: filter.offset,
    }
    .options()?;
    let result = state.audit.list(event, page).await?;
    Ok(Json(ListResponse {
        total: result.total,
        items: result
            .items
            .into_iter()
            .map(entry)
            .collect::<DomainResult<_>>()?,
    }))
}
