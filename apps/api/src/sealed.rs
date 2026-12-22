//! Encrypted accounts on the server: which key a record needs, and the conversion between the two
//! forms of an account.

pub(crate) mod plain;

use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::Response;
use milestones_core::domains::sealed::{
    ACCOUNT_ENCRYPTED, SealedChange, SealedService, Space, SpaceScope,
};
use milestones_core::{DomainError, DomainResult};
use milestones_database::DbPool;
use milestones_database::repositories::{PgConversionRepository, PgSealedRepository};
use milestones_middleware::{Caller, HttpError};
use rsauth::{Refusal, RsAuth, SharingService, VaultService, VaultStatus, admit};
use tokio::sync::{Semaphore, SemaphorePermit};
use uuid::Uuid;

/// A whole account is in memory while it is converted.
const CONVERSIONS: usize = 2;

pub struct Encryption {
    pub service: SealedService,
    pub conversion: PgConversionRepository,
    keys: Option<Keys>,
    conversions: Semaphore,
}

struct Keys {
    vault: Arc<VaultService>,
    sharing: Arc<SharingService>,
}

impl Encryption {
    pub fn new(db: &DbPool, auth: &RsAuth, owner_max_bytes: Option<u64>) -> Self {
        let keys = auth
            .vault()
            .zip(auth.sharing())
            .map(|(vault, sharing)| Keys {
                vault: Arc::clone(vault),
                sharing: Arc::clone(sharing),
            });
        Self {
            service: SealedService::new(Arc::new(PgSealedRepository::new(
                db.clone(),
                owner_max_bytes,
            ))),
            conversion: PgConversionRepository::new(db.clone()),
            keys,
            conversions: Semaphore::new(CONVERSIONS),
        }
    }

    pub fn is_available(&self) -> bool {
        self.keys.is_some()
    }

    fn keys(&self) -> Result<&Keys, HttpError> {
        self.keys.as_ref().ok_or(HttpError::Status {
            status: StatusCode::SERVICE_UNAVAILABLE,
            message: "This server does not offer encryption.",
            code: "ENCRYPTION_UNAVAILABLE",
        })
    }

    pub fn convert(&self) -> Result<SemaphorePermit<'_>, HttpError> {
        self.conversions
            .try_acquire()
            .map_err(|_| HttpError::Status {
                status: StatusCode::TOO_MANY_REQUESTS,
                message: "The server is busy with another account. Try again in a minute.",
                code: "ENCRYPTION_BUSY",
            })
    }

    /// The account has a vault. While it turns encryption on, its records are still plaintext.
    pub async fn require_vault(&self, account: Uuid) -> Result<VaultStatus, HttpError> {
        let status = self.keys()?.vault.status(account.into()).await?;
        status.ok_or_else(|| refused(Refusal::Off))
    }

    /// Every record is sealed with the current key of its space.
    pub async fn admit(
        &self,
        account: Uuid,
        spaces: &[Space],
        changes: &[SealedChange],
    ) -> Result<(), HttpError> {
        let keys = self.keys()?;
        for space in spaces {
            let status = match space.scope {
                SpaceScope::Account => keys.vault.status(account.into()).await?,
                SpaceScope::Goal(_) | SpaceScope::Project { .. } => {
                    let place = keys
                        .sharing
                        .membership(space.id.into(), account.into())
                        .await?;
                    // The owner's device has yet to give this account the key.
                    let place = place.ok_or_else(|| refused(Refusal::OtherKey))?;
                    Some(place.status())
                }
            };
            for change in changes.iter().filter(|change| change.space == space.id) {
                if let Some(content) = &change.content {
                    admit(status.as_ref(), Some(&content.kid)).map_err(refused)?;
                }
            }
        }
        Ok(())
    }

    /// Only a manager of an RSAuth group decides what it is for.
    pub async fn require_manager(&self, account: Uuid, group: Uuid) -> Result<(), HttpError> {
        let place = self
            .keys()?
            .sharing
            .membership(group.into(), account.into())
            .await?;
        if place.is_some_and(|place| place.manager) {
            return Ok(());
        }
        Err(DomainError::not_found("Group", group.to_string()).into())
    }

    pub async fn remove_group(&self, group: Uuid) -> Result<(), HttpError> {
        self.keys()?.sharing.remove(group.into()).await?;
        Ok(())
    }

    /// The routes and tools that work with plaintext are closed to an encrypted account.
    pub async fn require_plaintext(&self, account: Uuid) -> DomainResult<()> {
        if self.service.is_encrypted(account).await? {
            return Err(DomainError::business_rule(
                "This account is encrypted. Open it in an app that has its key.",
                ACCOUNT_ENCRYPTED,
            ));
        }
        Ok(())
    }
}

pub(crate) fn refused(refusal: Refusal) -> HttpError {
    DomainError::business_rule(refusal.to_string(), refusal.code()).into()
}

/// These neither read nor store a record. The cursor says only that something changed, and a chat
/// gets what the device sends with it.
const OPEN: [&str; 5] = [
    "/api/v1/changes",
    "/api/v1/changes/stream",
    "/api/v1/ai/provider",
    "/api/v1/ai/chat",
    "/api/v1/ai/context/chat",
];

pub(crate) async fn plaintext_only(
    State(encryption): State<Arc<Encryption>>,
    caller: Caller,
    request: Request,
    next: Next,
) -> Result<Response, HttpError> {
    if !OPEN.contains(&request.uri().path()) {
        encryption.require_plaintext(caller.user_id).await?;
    }
    Ok(next.run(request).await)
}
