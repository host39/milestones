//! Stateless MCP over Streamable HTTP for personal access tokens.

mod connections;
mod files;
pub(crate) mod oauth;
pub(crate) mod settings;

use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use axum::extract::{DefaultBodyLimit, Request, State, rejection::JsonRejection};
use axum::http::header::{ORIGIN, RETRY_AFTER};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::{Next, from_fn, map_response};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router, routing::post};
use milestones_core::domains::mcp::{McpGrant, McpOutcome, McpService};
use milestones_core::{BackupProjects, DomainError, DomainResult};
use milestones_database::repositories::Backup;
use milestones_middleware::{HttpError, TokenCaller};
use milestones_tools::rpc::{
    Connection, MAX_REQUEST_BYTES, Message, RpcError, VERSIONS, explain, respond,
};
use milestones_tools::{BackupState, Backups, ChangeLog, Claimed, Limiter, Services, Step};
use rsauth::{AccessTokenService, AuthError, RsAuth, Scope};
use serde_json::Value;
use uuid::Uuid;

use crate::config::AppState;
pub(crate) use crate::routes::mcp::files::AttachedFiles;
use crate::routes::private;
use crate::sealed::Encryption;
use crate::storage::backups::Exporter;

const PROTOCOL_VERSION: &str = "mcp-protocol-version";

pub(crate) struct Mcp {
    access: McpService,
    encryption: Arc<Encryption>,
    services: Services,
    limiter: Limiter,
    tokens: Option<Arc<AccessTokenService>>,
    token_days: u32,
}

impl Mcp {
    pub fn new(
        access: McpService,
        encryption: Arc<Encryption>,
        services: Services,
        auth: &RsAuth,
    ) -> Self {
        Self {
            access,
            encryption,
            services,
            limiter: Limiter::default(),
            tokens: auth.access_tokens().cloned(),
            token_days: u32::try_from(auth.config().access_token_max().as_hours() / 24)
                .unwrap_or(1),
        }
    }
}

fn backup(row: Backup) -> BackupState {
    BackupState {
        id: row.id,
        status: row.state,
        requested_at: row.requested_at,
        size_bytes: row.size_bytes,
        selected_projects: row.selected_projects,
        include_attachments: row.include_attachments,
    }
}

#[async_trait]
impl Backups for Exporter {
    async fn create(
        &self,
        owner: Uuid,
        projects: &BackupProjects,
        include_attachments: bool,
    ) -> DomainResult<BackupState> {
        self.repository
            .enqueue(owner, None, Some(projects), include_attachments)
            .await?
            .map(backup)
            .ok_or_else(|| {
                DomainError::business_rule(
                    "A backup with different options is already in progress.",
                    "BACKUP_IN_PROGRESS",
                )
            })
    }

    async fn current(&self, owner: Uuid, projects: &[Uuid]) -> DomainResult<Option<BackupState>> {
        Ok(self
            .repository
            .current_for_projects(owner, projects)
            .await?
            .map(backup))
    }
}

pub(crate) fn router(auth: &RsAuth) -> Router<AppState> {
    Router::new()
        .route("/mcp", post(receive))
        .route_layer(DefaultBodyLimit::max(MAX_REQUEST_BYTES))
        .route_layer(auth.guard().scope(Scope::Read))
        .route_layer(from_fn(transport))
        .route_layer(map_response(private))
}

async fn transport(request: Request, next: Next) -> Response {
    if request.headers().contains_key(ORIGIN) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if !valid_version_header(request.headers()) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    next.run(request).await
}

fn valid_version_header(headers: &HeaderMap) -> bool {
    let mut versions = headers.get_all(PROTOCOL_VERSION).iter();
    versions.next().is_none_or(|value| {
        value.to_str().is_ok_and(|value| VERSIONS.contains(&value)) && versions.next().is_none()
    })
}

/// One token of an account, or the account itself.
pub(crate) struct Caller<'a> {
    pub mcp: &'a Mcp,
    pub owner: Uuid,
    pub token: Option<Uuid>,
    pub writable: bool,
}

#[async_trait]
impl ChangeLog for Caller<'_> {
    async fn start(&self, tool: &str, record: Option<Uuid>) -> DomainResult<Uuid> {
        let token = self.token.ok_or_else(|| {
            DomainError::internal("api.mcp.action.token.missing", "No token to record")
        })?;
        let access = &self.mcp.access;
        access.start_action(self.owner, token, tool, record).await
    }

    async fn finish(
        &self,
        change: Uuid,
        record: Option<Uuid>,
        outcome: McpOutcome,
        undo: Option<&[Step]>,
    ) -> DomainResult<()> {
        let undo = undo
            .map(serde_json::to_value)
            .transpose()
            .map_err(|error| DomainError::internal("api.mcp.undo.encode.failed", error))?;
        let access = &self.mcp.access;
        access
            .finish_action(self.owner, change, record, outcome, undo)
            .await
    }

    async fn claim(&self, change: Uuid) -> DomainResult<Option<Claimed>> {
        let access = &self.mcp.access;
        let Some(undo) = access.claim_undo(self.owner, change, self.token).await? else {
            return Ok(None);
        };
        let steps = serde_json::from_value(undo.steps)
            .map_err(|error| DomainError::internal("api.mcp.undo.decode.failed", error))?;
        Ok(Some(Claimed {
            record: undo.record_id,
            steps,
        }))
    }

    async fn release(&self, change: Uuid) -> DomainResult<()> {
        self.mcp.access.release_undo(self.owner, change).await
    }
}

#[async_trait]
impl Connection for Caller<'_> {
    fn log(&self) -> &dyn ChangeLog {
        self
    }

    fn services(&self) -> &Services {
        &self.mcp.services
    }

    fn owner(&self) -> Uuid {
        self.owner
    }

    fn writable(&self) -> bool {
        self.writable
    }

    async fn grant(&self) -> Result<McpGrant, RpcError> {
        self.mcp
            .encryption
            .require_plaintext(self.owner)
            .await
            .map_err(|error| RpcError::turned_off(&explain(&error.into())))?;
        let token = self
            .token
            .ok_or_else(|| RpcError::turned_off("This request has no AI connection."))?;
        self.mcp
            .access
            .grant(self.owner, token)
            .await
            .map_err(RpcError::internal)?
            .ok_or_else(|| {
                RpcError::turned_off(
                    "MCP is off for this account. Turn it on in the MCP settings of Milestones.",
                )
            })
    }
}

async fn receive(
    State(state): State<AppState>,
    caller: TokenCaller,
    request: Result<Json<Value>, JsonRejection>,
) -> Response {
    match state
        .mcp
        .access
        .connected(caller.user_id, caller.token_id)
        .await
    {
        Ok(true) => {}
        Ok(false) => return HttpError::from(AuthError::Unauthorized).into_response(),
        Err(error) => return HttpError::from(error).into_response(),
    }
    if let Err(wait) = state.mcp.limiter.admit(caller.token_id, Instant::now()) {
        let seconds = wait.as_secs() + 1;
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [(RETRY_AFTER, seconds.to_string())],
        )
            .into_response();
    }
    let message = match request {
        Ok(Json(message)) => Message::read(message),
        Err(JsonRejection::JsonSyntaxError(_)) => Err(RpcError::parse()),
        Err(error) => return error.into_response(),
    };
    match message {
        Ok(Message::Request(request)) => {
            let caller = Caller {
                mcp: &state.mcp,
                owner: caller.user_id,
                token: Some(caller.token_id),
                writable: caller.writable,
            };
            Json(respond(&caller, request).await).into_response()
        }
        // Streamable HTTP acknowledges these without a body.
        Ok(Message::Notification) => StatusCode::ACCEPTED.into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, Json(error.response(&Value::Null))).into_response(),
    }
}
