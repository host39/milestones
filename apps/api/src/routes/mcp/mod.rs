//! Stateless MCP over Streamable HTTP for personal access tokens.

mod connections;
mod hosted_files;
pub(crate) mod oauth;
pub(crate) mod settings;

use std::sync::{Arc, Mutex};
use std::time::Instant;

use async_trait::async_trait;
use axum::extract::{DefaultBodyLimit, Request, State, rejection::JsonRejection};
use axum::http::header::{ORIGIN, RETRY_AFTER};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::{Next, from_fn, map_response};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router, routing::post};
use milestones_core::domains::mcp::{McpGrant, McpOutcome, McpService};
use milestones_core::{DomainError, DomainResult};
use milestones_middleware::{HttpError, TokenCaller};
use milestones_tools::rpc::{
    Connection, MAX_REQUEST_BYTES, Message, RpcError, VERSIONS, respond, respond_without_records,
};
use milestones_tools::{Access, ChangeLog, Claimed, Limiter, Services, Step};
use rsauth::{AccessTokenService, AuthError, RsAuth, Scope};
use serde_json::Value;
use uuid::Uuid;

use crate::config::AppState;
use crate::hosted::{Write, hosted_fault};
use crate::routes::private;

const PROTOCOL_VERSION: &str = "mcp-protocol-version";

pub(crate) struct Mcp {
    access: McpService,
    limiter: Limiter,
    tokens: Option<Arc<AccessTokenService>>,
    token_days: u32,
}

impl Mcp {
    pub fn new(access: McpService, auth: &RsAuth) -> Self {
        Self {
            access,
            limiter: Limiter::default(),
            tokens: auth.access_tokens().cloned(),
            token_days: u32::try_from(auth.config().access_token_max().as_hours() / 24)
                .unwrap_or(1),
        }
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

type Finished = (Uuid, Option<Uuid>, McpOutcome, Option<Value>);

#[derive(Default)]
struct PendingAction {
    started: Option<Uuid>,
    finished: Option<Finished>,
    claimed: Option<(Uuid, Claimed)>,
}

/// One token of an account, or the account itself.
pub(crate) struct Caller<'a> {
    pub mcp: &'a Mcp,
    pub owner: Uuid,
    pub token: Option<Uuid>,
    pending: Mutex<PendingAction>,
}

impl<'a> Caller<'a> {
    pub(crate) fn new(mcp: &'a Mcp, owner: Uuid, token: Option<Uuid>) -> Self {
        Self {
            mcp,
            owner,
            token,
            pending: Mutex::default(),
        }
    }

    async fn save(&self) -> DomainResult<()> {
        let finished = self.pending.lock().expect("MCP action").finished.take();
        if let Some((change, record, outcome, undo)) = finished {
            self.mcp
                .access
                .finish_action(self.owner, change, record, outcome, undo)
                .await?;
        }
        Ok(())
    }
}

#[async_trait]
impl ChangeLog for Caller<'_> {
    async fn start(&self, tool: &str, record: Option<Uuid>) -> DomainResult<Uuid> {
        let token = self.token.ok_or_else(|| {
            DomainError::internal("api.mcp.action.token.missing", "No token to record")
        })?;
        if let Some(existing) = self.pending.lock().expect("MCP action").started {
            return Ok(existing);
        }
        let id = self
            .mcp
            .access
            .start_action(self.owner, token, tool, record)
            .await?;
        self.pending.lock().expect("MCP action").started = Some(id);
        Ok(id)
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
        self.pending.lock().expect("MCP action").finished = Some((change, record, outcome, undo));
        Ok(())
    }

    async fn claim(&self, change: Uuid) -> DomainResult<Option<Claimed>> {
        if let Some((id, claimed)) = &self.pending.lock().expect("MCP action").claimed
            && *id == change
        {
            return Ok(Some(claimed.clone()));
        }
        let access = &self.mcp.access;
        let Some(undo) = access.claim_undo(self.owner, change, self.token).await? else {
            return Ok(None);
        };
        let steps = serde_json::from_value(undo.steps)
            .map_err(|error| DomainError::internal("api.mcp.undo.decode.failed", error))?;
        let claimed = Claimed {
            record: undo.record_id,
            steps,
        };
        self.pending.lock().expect("MCP action").claimed = Some((change, claimed.clone()));
        Ok(Some(claimed))
    }

    async fn release(&self, change: Uuid) -> DomainResult<()> {
        let claimed = self.pending.lock().expect("MCP action").claimed.take();
        if claimed.is_some_and(|(id, _)| id == change) {
            self.mcp.access.release_undo(self.owner, change).await?;
        }
        Ok(())
    }
}

struct ConnectionOf<'a> {
    log: &'a Caller<'a>,
    services: Services,
    grant: McpGrant,
    writable: bool,
}

#[async_trait]
impl Connection for ConnectionOf<'_> {
    fn log(&self) -> &dyn ChangeLog {
        self.log
    }

    fn services(&self) -> &Services {
        &self.services
    }

    fn owner(&self) -> Uuid {
        self.log.owner
    }

    fn writable(&self) -> bool {
        self.writable
    }

    async fn grant(&self) -> Result<McpGrant, RpcError> {
        Ok(self.grant.clone())
    }
}

async fn call(
    state: AppState,
    caller: TokenCaller,
    headers: HeaderMap,
    request: milestones_tools::rpc::Request,
) -> Value {
    if !request.needs_records() {
        return respond_without_records(request);
    }
    let id = request.id().clone();
    let mcp = Arc::clone(&state.mcp);
    let consent = match mcp.access.grant(caller.user_id, caller.token_id).await {
        Ok(Some(allowed)) => allowed,
        Ok(None) => return RpcError::turned_off("MCP is paused for this account.").response(&id),
        Err(error) => return RpcError::internal(error).response(&id),
    };
    let write = if caller.writable {
        match state
            .hosted
            .mcp_write(caller.token_id, caller.user_id, headers)
        {
            Ok(write) => write,
            Err(_) => return RpcError::failed("Sign in again.").response(&id),
        }
    } else {
        Write::ReadOnly
    };
    let hosted = Arc::clone(&state.hosted);
    let result = hosted
        .run(
            state,
            caller.user_id,
            "milestones.mcp.tool",
            write,
            async move |engine| {
                let mut grant = consent;
                let mut projects = engine.assistant_projects();
                if !grant.every_project {
                    projects.retain(|project| grant.projects.contains(project));
                }
                grant.projects = projects;
                let audit = Caller::new(&mcp, caller.user_id, Some(caller.token_id));
                let (files, jobs) = tokio::sync::mpsc::channel(1);
                let connection = ConnectionOf {
                    log: &audit,
                    services: Services::from_planning(
                        engine.services(),
                        Some(Arc::new(hosted_files::FilesOf(files))),
                    ),
                    grant,
                    writable: caller.writable,
                };
                let answer = if request.tool().is_some_and(|tool| {
                    tool.access != Access::Read && tool.name != "add_attachment"
                }) {
                    match engine
                        .change(async || {
                            let output = respond(&connection, request.clone()).await;
                            let succeeded = output["result"]["isError"] == false;
                            (output, succeeded)
                        })
                        .await
                    {
                        Ok(answer) => answer,
                        Err(fault) => return Err(hosted_fault(fault).await),
                    }
                } else {
                    hosted_files::serve(&engine, jobs, respond(&connection, request)).await
                };
                if let Err(error) = audit.save().await {
                    tracing::error!(%error, "api.mcp.action.save.failed");
                }
                Ok(answer)
            },
        )
        .await;
    match result {
        Ok(answer) => answer,
        Err(error) => {
            let response = error.into_response();
            let message = axum::body::to_bytes(response.into_body(), 4096)
                .await
                .ok()
                .and_then(|body| serde_json::from_slice::<Value>(&body).ok())
                .and_then(|body| body["error"].as_str().map(str::to_owned))
                .unwrap_or_else(|| "This account could not be opened for the tool.".into());
            RpcError::failed(&message).response(&id)
        }
    }
}

async fn receive(
    State(state): State<AppState>,
    caller: TokenCaller,
    headers: HeaderMap,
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
            Json(call(state, caller, headers, request).await).into_response()
        }
        // Streamable HTTP acknowledges these without a body.
        Ok(Message::Notification) => StatusCode::ACCEPTED.into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, Json(error.response(&Value::Null))).into_response(),
    }
}
