//! Bounded, account-scoped execution of the same engine used by installed devices.

use std::cell::Cell;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use axum::body::{Body, to_bytes};
use axum::http::{HeaderMap, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use milestones_client::{Call, Engine, Fault, HostedProject, Me, Payload, Reply, Server};
use milestones_contracts::sealed::SaveSealedRequest;
use milestones_core::domains::mcp::McpGrant;
use milestones_core::{DomainError, DomainResult, Role};
use milestones_database::repositories::{WriteSession, with_mcp_write, with_write_session};
use milestones_middleware::{Caller, HttpError, StreamSession, StreamVerifier, TokenCaller};
use rsauth::vault::{DataKey, Keys, Kid};
use rsauth::{AuthError, AuthMethod, AuthService, Principal, PublicKey, RsAuth, Vault};
use serde::Serialize;
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use crate::AppState;
use crate::admission::Queue;
use crate::routes::mcp::Mcp;
use crate::routes::sealed;

mod publish;

const MAX_SNAPSHOT_BYTES: usize = 32 * 1024 * 1024;
const TOO_LARGE_CODE: &str = "HOSTED_PLANNING_TOO_LARGE";
const TOO_LARGE_MESSAGE: &str =
    "This account is too large to open on the server. Open it on a device.";
const JOB_TIMEOUT: Duration = Duration::from_secs(30);

pub(crate) struct Hosted {
    auth: Arc<AuthService>,
    slots: Queue,
    verifier: StreamVerifier,
}

impl Hosted {
    pub(crate) fn new(auth: &RsAuth) -> Self {
        Self {
            auth: Arc::clone(auth.service()),
            slots: Queue::new(1, "HOSTED_PLANNING_BUSY"),
            verifier: StreamVerifier::new(auth),
        }
    }

    pub(crate) fn mcp_access(
        &self,
        caller: TokenCaller,
        headers: HeaderMap,
        consent: McpGrant,
    ) -> Result<Write, HttpError> {
        let owner = Caller {
            user_id: caller.user_id,
        };
        Ok(Write::Mcp {
            caller,
            credential: Arc::new(self.verifier.session(owner, headers)?),
            consent: Arc::new(consent),
        })
    }

    pub(crate) fn owner_read(
        &self,
        caller: Caller,
        headers: HeaderMap,
    ) -> Result<Write, HttpError> {
        Ok(Write::ReadOnly(Arc::new(
            self.verifier.session(caller, headers)?,
        )))
    }

    pub(crate) fn owner_write(
        &self,
        caller: Caller,
        headers: HeaderMap,
    ) -> Result<Write, HttpError> {
        Ok(Write::Owner(Arc::new(
            self.verifier.session(caller, headers)?,
        )))
    }

    pub(crate) async fn run<T: Send + 'static>(
        self: &Arc<Self>,
        state: AppState,
        owner: Uuid,
        reason: &'static str,
        write: Write,
        work: impl AsyncFnOnce(Engine<Transport>) -> Result<T, HttpError> + Send + 'static,
    ) -> Result<T, HttpError> {
        let started = Instant::now();
        let mcp = Arc::clone(&state.mcp);
        let (permit, keys_guard, user) = tokio::time::timeout(JOB_TIMEOUT, async {
            let turn = self.slots.reserve(owner).await?;
            let permit = self.slots.start(turn).await;
            let keys_guard = state.encryption.guard_records(owner, &[]).await?;
            let user = self
                .auth
                .user(owner.into())
                .await?
                .filter(rsauth::User::is_active)
                .ok_or(AuthError::Unauthorized)?;
            // Admission can wait for both the worker and the account's keys. Recheck
            // the original authorization before asking the provider to open the vault.
            write.recheck(owner, &mcp).await?;
            Ok::<_, HttpError>((permit, keys_guard, user))
        })
        .await
        .map_err(|_| too_long())??;
        let account = Me {
            id: owner,
            name: user.display_name.as_str().to_owned(),
            username: user.username.as_str().to_owned(),
        };
        // This principal only reaches the provider's read APIs in Transport.
        let principal =
            Principal::external(user.id, user.username, user.role, AuthMethod::Password);
        let auth = Arc::clone(&self.auth);
        let runtime = tokio::runtime::Handle::current();
        let remaining = JOB_TIMEOUT.saturating_sub(started.elapsed());
        self.auth
            .vault()
            .open_for(user.id, reason, |key| async move {
                let kid = Kid::parse(key.kid().as_str()).map_err(vault_fault)?;
                let keys = Keys::new(DataKey::new(*key.bytes()), kid);
                let task = tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    let _keys = keys_guard;
                    runtime.block_on(async {
                        tokio::time::timeout(remaining, async {
                            // Only check size after the provider authorizes this opening. The
                            // response budget still covers metadata and concurrent changes.
                            if state
                                .encryption
                                .snapshot_exceeds(owner, MAX_SNAPSHOT_BYTES)
                                .await?
                            {
                                return Err(HttpError::Status {
                                    status: StatusCode::UNPROCESSABLE_ENTITY,
                                    code: TOO_LARGE_CODE,
                                    message: TOO_LARGE_MESSAGE,
                                });
                            }
                            let transport = Transport {
                                state,
                                auth,
                                principal,
                                budget: Cell::new(MAX_SNAPSHOT_BYTES),
                                write: write.clone(),
                            };
                            let engine = match Engine::open_hosted(transport, account, keys).await {
                                Ok(engine) => engine,
                                Err(fault) => return Err(hosted_fault(fault).await),
                            };
                            let answer = work(engine).await;
                            write.recheck(owner, &mcp).await?;
                            answer
                        })
                        .await
                        .map_err(|_| too_long())?
                    })
                });
                task.await
                    .map_err(|error| DomainError::internal("api.hosted.worker.failed", error))?
            })
            .await
    }
}

fn too_long() -> HttpError {
    HttpError::Status {
        status: StatusCode::SERVICE_UNAVAILABLE,
        message: "The server could not open this account in time.",
        code: "HOSTED_PLANNING_TIMEOUT",
    }
}

fn vault_fault(error: rsauth::vault::VaultError) -> HttpError {
    DomainError::internal("api.hosted.key.invalid", error).into()
}

pub(crate) async fn hosted_fault(fault: Fault) -> HttpError {
    let (code, message) = fault.explain().await;
    DomainError::business_rule(message, code).into()
}

pub(crate) struct Transport {
    state: AppState,
    auth: Arc<AuthService>,
    principal: Principal,
    budget: Cell<usize>,
    write: Write,
}

#[derive(Clone)]
pub(crate) enum Write {
    ReadOnly(Arc<StreamSession>),
    Maintenance,
    Mcp {
        caller: TokenCaller,
        credential: Arc<StreamSession>,
        consent: Arc<McpGrant>,
    },
    Owner(Arc<StreamSession>),
}

impl Write {
    async fn recheck(&self, owner: Uuid, mcp: &Mcp) -> Result<(), HttpError> {
        match self {
            Self::Maintenance => {}
            Self::ReadOnly(session) | Self::Owner(session) => {
                session.verify_session(owner).await?;
            }
            Self::Mcp {
                caller,
                credential,
                consent,
            } => {
                credential.verify_token(*caller).await?;
                if caller.user_id != owner
                    || mcp.grant(*caller).await?.as_ref() != Some(consent.as_ref())
                {
                    return Err(AuthError::Unauthorized.into());
                }
            }
        }
        Ok(())
    }
}

struct Session(Arc<StreamSession>);

#[async_trait]
impl WriteSession for Session {
    async fn identity(&self) -> DomainResult<(Uuid, String)> {
        self.0.write_identity().await
    }
}

#[derive(Clone, Copy)]
pub(crate) struct HostedRead;

#[async_trait(?Send)]
impl Server for Transport {
    fn hosted(&self) -> bool {
        true
    }

    async fn publish_project(
        &self,
        project: HostedProject,
        records: SaveSealedRequest,
    ) -> Result<(), Fault> {
        self.publish(project, records).await.map_err(|error| {
            let status = error.into_response().status();
            tracing::warn!(%status, "api.hosted.project.unpublished");
            Fault::Domain(DomainError::business_rule(
                "The project could not be shared. Refresh and move it in the Milestones app.",
                "SHARING_UNAVAILABLE",
            ))
        })
    }

    async fn send(&self, call: Call) -> Option<Reply> {
        let response = match self.route(call).await {
            Ok(response) => response,
            Err(error) => error.into_response(),
        };
        let (parts, body) = response.into_parts();
        let budget = self.budget.get();
        let Ok(body) = to_bytes(body, budget).await else {
            return Some(Reply {
                status: 422,
                headers: Vec::new(),
                body: json!({"code":TOO_LARGE_CODE, "error":TOO_LARGE_MESSAGE})
                    .to_string()
                    .into_bytes(),
            });
        };
        self.budget.set(budget - body.len());
        Some(Reply {
            status: parts.status.as_u16(),
            headers: parts
                .headers
                .iter()
                .filter_map(|(name, value)| {
                    Some((name.to_string(), value.to_str().ok()?.to_owned()))
                })
                .collect(),
            body: body.to_vec(),
        })
    }
}

impl Transport {
    async fn route(&self, call: Call) -> Result<Response, HttpError> {
        let (path, query) = call.path.split_once('?').unwrap_or((&call.path, ""));
        let owner = self.principal.user_id.as_uuid();
        let vault = self.auth.vault();
        let sharing = self.auth.sharing();
        let user = &self.principal;
        match (call.method.as_str(), path) {
            ("GET", "/api/auth/vault") => Ok(data(header(vault.get(user).await?))),
            ("GET", "/api/auth/vault/retired") => {
                let items: Vec<_> = vault
                    .retired(user)
                    .await?
                    .into_iter()
                    .map(|retired| {
                        let next = retired.next.as_ref();
                        json!({
                            "kid": retired.kid.as_str(), "epoch": retired.epoch,
                            "nextKid": next.map(|next| next.kid.as_str()),
                            "seal": next.map(|next| next.seal.as_str()),
                            "wrap": next.map(|next| next.wrap.as_str()),
                        })
                    })
                    .collect();
                Ok(list(items))
            }
            ("GET", "/api/auth/sharing") => {
                let row = sharing.get(user).await?;
                Ok(data(json!({
                    "revision": row.revision, "kid": row.kid.as_str(),
                    "publicKey": public(row.public_key),
                    "sealed": row.sealed.as_str(), "trust": row.trust.as_str(),
                })))
            }
            ("GET", path) if path.starts_with("/api/auth/sharing/people/") => {
                let id = Uuid::try_parse(path.trim_start_matches("/api/auth/sharing/people/"))
                    .map_err(|_| AuthError::not_found("Person"))?;
                self.project_access(owner).await?;
                let key = vault
                    .open_for_job(owner.into(), "milestones.mcp.move", async |job| {
                        sharing.for_job(job).person(id.into()).await
                    })
                    .await?;
                Ok(data(public(key)))
            }
            ("GET", "/api/auth/sharing/groups") => {
                let items: Vec<_> = sharing.groups(user).await?.into_iter().map(|place| {
                    json!({"id": place.group.to_string(), "manager": place.manager, "accepted": place.accepted})
                }).collect();
                Ok(list(items))
            }
            ("GET", path) if path.starts_with("/api/auth/sharing/groups/") => {
                let id = Uuid::try_parse(path.trim_start_matches("/api/auth/sharing/groups/"))
                    .map_err(|_| AuthError::not_found("Group"))?;
                self.state
                    .encryption
                    .service
                    .space(owner, id, Role::Owner)
                    .await?;
                let from = query
                    .strip_prefix("from=")
                    .and_then(|epoch| epoch.parse().ok());
                let view = sharing.group(user, id.into(), from).await?;
                Ok(data(json!({
                    "grant": view.grant.as_str(),
                    "headers": view.headers.iter().map(|row| json!({
                        "header": row.header, "signature": row.signature.as_str(),
                    })).collect::<Vec<_>>(),
                    "past": view.past.iter().map(|row| json!({
                        "kid": row.kid.as_str(), "nextKid": row.next_kid.as_str(), "wrap": row.wrap.as_str(),
                    })).collect::<Vec<_>>(),
                    "members": view.group.members.iter().map(|row| row.user_id.to_string()).collect::<Vec<_>>(),
                    "openToServer": view.open_to_server.iter().map(ToString::to_string).collect::<Vec<_>>(),
                })))
            }
            ("GET", "/api/v1/sealed/spaces") | ("POST", "/api/v1/sealed/names") => {
                self.sealed(call).await
            }
            ("POST", "/api/v1/sealed/changes" | "/api/v1/sealed/restore") => {
                self.write_sealed(call).await
            }
            ("GET", path) if path.starts_with("/api/v1/sealed/files/") => {
                let id = Uuid::try_parse(path.trim_start_matches("/api/v1/sealed/files/"))
                    .map_err(|_| AuthError::not_found("File"))?;
                let file = self.state.encryption.service.file(owner, id).await?;
                if file.owner != owner {
                    return Err(AuthError::not_found("File").into());
                }
                self.sealed(call).await
            }
            ("POST", path)
                if path.starts_with("/api/v1/sealed/spaces/") && path.ends_with("/files") =>
            {
                let id = path
                    .trim_start_matches("/api/v1/sealed/spaces/")
                    .trim_end_matches("/files");
                let id = Uuid::try_parse(id).map_err(|_| AuthError::not_found("Space"))?;
                self.state
                    .encryption
                    .service
                    .space(owner, id, Role::Owner)
                    .await?;
                self.write_sealed(call).await
            }
            ("GET", path)
                if path.starts_with("/api/v1/sealed/spaces/") && path.ends_with("/records") =>
            {
                let id = path
                    .trim_start_matches("/api/v1/sealed/spaces/")
                    .trim_end_matches("/records");
                let id = Uuid::try_parse(id).map_err(|_| AuthError::not_found("Space"))?;
                self.state
                    .encryption
                    .service
                    .space(owner, id, Role::Owner)
                    .await?;
                self.sealed(call).await
            }
            _ => Err(HttpError::Status {
                status: StatusCode::FORBIDDEN,
                message: "This operation needs an unlocked device.",
                code: "HOSTED_OPERATION_UNAVAILABLE",
            }),
        }
    }

    async fn write_sealed(&self, call: Call) -> Result<Response, HttpError> {
        let owner = self.principal.user_id.as_uuid();
        match &self.write {
            Write::ReadOnly(_) => Err(write_required()),
            Write::Maintenance => self.sealed(call).await,
            Write::Mcp {
                caller,
                credential,
                consent,
            } => {
                if !caller.writable {
                    return Err(write_required());
                }
                credential.verify_token(*caller).await?;
                with_mcp_write(
                    owner,
                    caller.token_id,
                    Arc::clone(consent),
                    self.sealed(call),
                )
                .await
            }
            Write::Owner(session) => {
                with_write_session(owner, Session(Arc::clone(session)), self.sealed(call)).await
            }
        }
    }

    async fn sealed(&self, call: Call) -> Result<Response, HttpError> {
        let mut builder = Request::builder()
            .method(call.method.as_str())
            .uri(call.path)
            .extension(Caller {
                user_id: self.principal.user_id.as_uuid(),
            })
            .extension(HostedRead);
        for (name, value) in call.headers {
            builder = builder.header(name, value);
        }
        let body = match call.payload {
            Payload::Empty => Body::empty(),
            Payload::Json(text) => {
                builder = builder.header("content-type", "application/json");
                Body::from(text)
            }
            Payload::Bytes(bytes) => Body::from(bytes),
        };
        let request = builder
            .body(body)
            .map_err(|error| DomainError::internal("api.hosted.request.invalid", error))?;
        let (router, _) = sealed::router()
            .merge(sealed::uploads())
            .with_state(self.state.clone())
            .split_for_parts();
        Ok(router
            .oneshot(request)
            .await
            .expect("infallible sealed router"))
    }
}

fn write_required() -> HttpError {
    HttpError::Status {
        status: StatusCode::FORBIDDEN,
        message: "This connection only permits reading.",
        code: "HOSTED_WRITE_FORBIDDEN",
    }
}

fn data(value: impl Serialize) -> Response {
    axum::Json(json!({"data": value})).into_response()
}

fn list(items: Vec<Value>) -> Response {
    axum::Json(json!({"total": items.len(), "items": items})).into_response()
}

fn public(key: PublicKey) -> Value {
    json!({"scheme": key.scheme, "encryption": key.encryption.as_str(), "signing": key.signing.as_str()})
}

fn header(vault: Vault) -> Value {
    let slots: Vec<_> = vault
        .slots
        .into_iter()
        .map(|slot| {
            json!({
                "id": slot.id.to_string(), "kind": slot.kind.as_str(),
                "scheme": slot.scheme.as_str(), "label": slot.label.as_str(),
                "wrap": slot.wrap.as_ref().map_or("", |wrap| wrap.as_str()),
                "kdf": slot.kdf.as_ref().map(|kdf| json!({
                    "alg": kdf.alg, "m": kdf.memory, "t": kdf.passes,
                    "p": kdf.lanes, "salt": kdf.salt.as_str(),
                })),
                "prfSalt": slot.prf_salt.as_ref().map(|salt| salt.as_str()),
                "credentialId": slot.credential_id.as_ref().map(|id| id.as_str()),
                "rpId": slot.rp_id.as_ref().map(|id| id.as_str()),
                "salt": slot.salt.as_ref().map(|salt| salt.as_str()),
            })
        })
        .collect();
    json!({
        "scheme": vault.scheme.as_str(), "kid": vault.kid.as_str(),
        "epoch": vault.epoch, "verifier": vault.verifier.as_str(),
        "seal": vault.seal.as_str(), "slots": slots,
    })
}
