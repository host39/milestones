//! Which key a record needs, and where the caller is allowed to store it.

use std::sync::Arc;

use axum::extract::{OriginalUri, Request, State};
use axum::http::{Method, header::AUTHORIZATION};
use axum::middleware::Next;
use axum::response::Response;
use milestones_core::DomainError;
use milestones_core::domains::sealed::{SealedChange, SealedService, Space, SpaceScope};
use milestones_database::DbPool;
use milestones_database::repositories::{KeyWriteGuard, KeyWrites, PgSealedRepository};
use milestones_middleware::HttpError;
use rsauth::{
    AuthError, AuthService, Refusal, RsAuth, SharingService, VaultService, VaultStatus, admit,
    bearer,
};
use uuid::Uuid;

use crate::admission::Queue;

/// Whole-account backup imports are admitted separately from ordinary changes.
const RESTORES: usize = 2;

pub struct Encryption {
    pub service: SealedService,
    records: Arc<PgSealedRepository>,
    keys: Keys,
    gate: KeyWrites,
    pub(crate) restores: Queue,
}

struct Keys {
    vault: Arc<VaultService>,
    sharing: Arc<SharingService>,
}

impl Encryption {
    pub fn new(
        db: &DbPool,
        auth: &RsAuth,
        owner_max_bytes: Option<u64>,
        sealed_max_bytes: u64,
    ) -> Self {
        let keys = Keys {
            vault: Arc::clone(auth.vault()),
            sharing: Arc::clone(auth.sharing()),
        };
        let records = Arc::new(PgSealedRepository::new(
            db.clone(),
            owner_max_bytes,
            sealed_max_bytes,
        ));
        Self {
            service: SealedService::new(records.clone()),
            records,
            keys,
            gate: KeyWrites::new(db),
            restores: Queue::uploads(RESTORES, "ENCRYPTION_BUSY"),
        }
    }

    pub(crate) async fn taskies_positions(
        &self,
        owner: Uuid,
        after: i64,
    ) -> milestones_core::DomainResult<Vec<(String, Uuid, i64)>> {
        self.records.taskies_positions(owner, after).await
    }

    pub(crate) async fn server_can_open(&self, owner: Uuid) -> Result<bool, AuthError> {
        self.keys.vault.server_can_open(owner.into()).await
    }

    pub(crate) async fn due_accounts(&self) -> milestones_core::DomainResult<Vec<Uuid>> {
        self.records.due_accounts().await
    }

    pub(crate) async fn schedule_next(
        &self,
        owner: Uuid,
        succeeded: bool,
    ) -> milestones_core::DomainResult<()> {
        self.records.schedule_next(owner, succeeded).await
    }

    pub(crate) async fn initialize_account(&self, owner: Uuid) -> Result<(), HttpError> {
        if self.records.initialize_account(owner).await? {
            Ok(())
        } else {
            Err(refused(Refusal::NoVault))
        }
    }

    /// RSAuth must have initialized the account before Milestones accepts records.
    pub async fn require_vault(&self, account: Uuid) -> Result<VaultStatus, HttpError> {
        let status = self.keys.vault.status(account.into()).await?;
        status.ok_or_else(|| rsauth::AuthError::VaultMissing.into())
    }

    pub async fn guard_records(
        &self,
        account: Uuid,
        spaces: &[Space],
    ) -> Result<KeyWriteGuard, HttpError> {
        let ids =
            std::iter::once(account).chain(spaces.iter().flat_map(|space| [space.id, space.owner]));
        Ok(self.gate.lock(ids, false).await?)
    }

    /// Every record is sealed with the current key of its space.
    pub async fn admit(
        &self,
        account: Uuid,
        spaces: &[Space],
        changes: &[SealedChange],
    ) -> Result<(), HttpError> {
        let keys = &self.keys;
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
                admit(status.as_ref(), Some(&change.content.kid)).map_err(refused)?;
            }
        }
        Ok(())
    }

    /// Only a manager of an RSAuth group decides what it is for.
    pub async fn require_manager(&self, account: Uuid, group: Uuid) -> Result<(), HttpError> {
        let place = self
            .keys
            .sharing
            .membership(group.into(), account.into())
            .await?;
        if place.is_some_and(|place| place.manager) {
            return Ok(());
        }
        Err(DomainError::not_found("Group", group.to_string()).into())
    }

    pub async fn remove_group(&self, group: Uuid) -> Result<(), HttpError> {
        let _guard = self.gate.lock([group], true).await?;
        self.keys.sharing.remove(group.into()).await?;
        Ok(())
    }
}

pub(crate) fn refused(refusal: Refusal) -> HttpError {
    DomainError::business_rule(refusal.to_string(), refusal.code()).into()
}

/// Serialize provider key and membership changes with record admission across instances.
pub(crate) async fn guard_provider_writes(
    State((encryption, auth)): State<(Arc<Encryption>, Arc<AuthService>)>,
    request: Request,
    next: Next,
) -> Result<Response, HttpError> {
    let path = request
        .extensions()
        .get::<OriginalUri>()
        .map_or_else(|| request.uri().path(), |uri| uri.0.path());
    let path = path.strip_prefix("/web").unwrap_or(path);
    let Some(path) = path.strip_prefix("/api/auth/") else {
        return Ok(next.run(request).await);
    };
    let method = request.method();
    let group = path
        .strip_prefix("sharing/groups/")
        .and_then(|path| path.split('/').next())
        .and_then(|id| id.parse().ok());
    if method == Method::GET
        || method == Method::HEAD
        || !(group.is_some()
            || path == "sharing"
            || path == "vault"
            || path.starts_with("vault/") && path != "vault/open")
    {
        return Ok(next.run(request).await);
    }

    let credential = request
        .headers()
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(bearer)
        .ok_or(AuthError::Unauthorized)?;
    let principal = auth.verify(credential).await?;
    let ids = std::iter::once(principal.user_id.as_uuid()).chain(group);
    let _guard = encryption.gate.lock(ids, true).await?;
    Ok(next.run(request).await)
}
