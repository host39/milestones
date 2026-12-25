//! Account-mode checks around RSAuth's own vault and password handlers.

use std::sync::Arc;

use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::http::header::AUTHORIZATION;
use axum::http::{Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use milestones_core::DomainError;
use milestones_database::{DbPool, repositories::lock_credentials};
use milestones_middleware::{HttpError, deadline::within};
use milestones_planning::OWNER_HEADER;
use rsauth::{AuthError, AuthService, RsAuth, VaultService, bearer};
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::{BrowserRequest, Encryption};

const PROVIDER_BODY_LIMIT: usize = 2 * 1024 * 1024;

pub(crate) struct Changes {
    auth: Arc<AuthService>,
    vault: Option<Arc<VaultService>>,
    encryption: Arc<Encryption>,
    db: DbPool,
    locks: Option<Semaphore>,
}

impl Changes {
    pub(crate) fn new(auth: &RsAuth, encryption: Arc<Encryption>, db: DbPool) -> Arc<Self> {
        // The lock holds one connection while the provider uses another from the same pool.
        let slots = db.options().get_max_connections() / 2;
        Arc::new(Self {
            auth: Arc::clone(auth.service()),
            vault: auth.vault().cloned(),
            encryption,
            db,
            locks: (slots > 0).then(|| Semaphore::new(slots as usize)),
        })
    }

    async fn require_no_vault(&self, owner: Uuid) -> Result<(), HttpError> {
        let vault = match &self.vault {
            Some(vault) => vault.status(owner.into()).await?.is_some(),
            None => false,
        };
        if vault || self.encryption.service.is_encrypted(owner).await? {
            return Err(HttpError::Status {
                status: StatusCode::CONFLICT,
                message: "Changing your password here requires an account without an encryption vault.",
                code: "PASSWORD_VAULT_PRESENT",
            });
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum Change {
    StartPassword,
    FinishPassword,
    CreateVault,
}

impl Change {
    fn select(changes: &Changes, request: &Request) -> Option<Self> {
        if request.method() != Method::POST {
            return None;
        }
        let browser = request.extensions().get::<BrowserRequest>().is_some();
        match request.uri().path() {
            "/api/auth/opaque/password/start" if browser => Some(Self::StartPassword),
            "/api/auth/opaque/password/finish" if browser => Some(Self::FinishPassword),
            "/api/auth/vault" if changes.vault.is_some() && changes.locks.is_some() => {
                Some(Self::CreateVault)
            }
            _ => None,
        }
    }
}

pub(crate) async fn guard(
    State(changes): State<Arc<Changes>>,
    request: Request,
    next: Next,
) -> Response {
    let Some(change) = Change::select(&changes, &request) else {
        return next.run(request).await;
    };
    within(async {
        match proceed(&changes, change, request, next).await {
            Ok(response) => response,
            Err(error) => error.into_response(),
        }
    })
    .await
}

fn busy() -> HttpError {
    HttpError::Status {
        status: StatusCode::CONFLICT,
        message: "An account change is running. Try again after it finishes.",
        code: "ACCOUNT_CHANGE_BUSY",
    }
}

async fn proceed(
    changes: &Changes,
    change: Change,
    request: Request,
    next: Next,
) -> Result<Response, HttpError> {
    let headers = request.headers();
    let token = headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(bearer)
        .ok_or(AuthError::Unauthorized)?;
    let caller = changes.auth.verify(token).await?;
    caller.require_sign_in()?;
    let owner = caller.user_id.as_uuid();
    let password = !matches!(change, Change::CreateVault);
    if password
        && !headers
            .get_all(OWNER_HEADER)
            .iter()
            .eq([owner.to_string().as_str()])
    {
        return Err(HttpError::Status {
            status: StatusCode::PRECONDITION_FAILED,
            message: "The signed-in account has changed. Check your account and try again.",
            code: "ACCOUNT_CHANGED",
        });
    }
    let locks = match (&changes.vault, &changes.locks, change) {
        (None, _, _) | (_, Some(_), Change::StartPassword) => {
            changes.require_no_vault(owner).await?;
            return Ok(next.run(request).await);
        }
        (_, Some(locks), _) => locks,
        _ => {
            return Err(HttpError::Status {
                status: StatusCode::SERVICE_UNAVAILABLE,
                message: "Browser password changes require at least two database connections when vaults are enabled.",
                code: "PASSWORD_CHANGE_UNAVAILABLE",
            });
        }
    };

    // Receive the whole request under the deadline before reserving a connection or a lock.
    let (parts, body) = request.into_parts();
    let body = to_bytes(body, PROVIDER_BODY_LIMIT).await.map_err(|error| {
        if std::error::Error::source(&error)
            .is_some_and(|source| source.is::<http_body_util::LengthLimitError>())
        {
            HttpError::Status {
                status: StatusCode::PAYLOAD_TOO_LARGE,
                message: "Request body is too large.",
                code: "PAYLOAD_TOO_LARGE",
            }
        } else {
            DomainError::validation("Could not read the request body.").into()
        }
    })?;
    // Let unrelated accounts wait under the request deadline before taking a connection.
    let _slot = locks
        .acquire()
        .await
        .expect("open account change semaphore");
    let lock = lock_credentials(&changes.db, owner)
        .await?
        .ok_or_else(busy)?;
    if password {
        changes.require_no_vault(owner).await?;
    }
    let response = next.run(Request::from_parts(parts, Body::from(body))).await;
    // The provider owns the result and used its own transaction. This one only releases a lock.
    if let Err(error) = lock.rollback().await {
        tracing::error!(error = %error, "api.account.guard.release.failed");
    }
    Ok(response)
}
