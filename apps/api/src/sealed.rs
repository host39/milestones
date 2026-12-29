//! Which key a record needs, and where the caller is allowed to store it.

use std::sync::Arc;

use axum::extract::{OriginalUri, Request, State};
use axum::http::{Method, header::AUTHORIZATION};
use axum::middleware::Next;
use axum::response::Response;
use milestones_core::DomainError;
use milestones_core::domains::sealed::{
    SealedChange, SealedService, Space, SpaceScope, VAULT_MISSING,
};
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
    pub(crate) records: Arc<PgSealedRepository>,
    keys: Keys,
    pub(crate) gate: KeyWrites,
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
            crate::operator_sealer(auth),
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

    pub(crate) async fn snapshot_exceeds(
        &self,
        owner: Uuid,
        limit: usize,
    ) -> milestones_core::DomainResult<bool> {
        self.records.snapshot_exceeds(owner, limit).await
    }

    pub(crate) async fn taskies_positions(
        &self,
        owner: Uuid,
    ) -> milestones_core::DomainResult<milestones_core::domains::taskies::TaskiesFeed> {
        self.records.taskies_positions(owner).await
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
            // The sync endpoint reports the same conflict as SealedService::require_initialized.
            Err(DomainError::business_rule(Refusal::NoVault.to_string(), VAULT_MISSING).into())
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

    /// Reconcile a failed or interrupted group creation. A committed publication
    /// consumes the marker, even when the caller never received its response.
    pub(crate) async fn discard_unpublished(
        &self,
        group: Uuid,
    ) -> Result<(), milestones_core::BoxError> {
        let _guard = match self.gate.lock([group], true).await {
            Err(error) if error.code() == "ENCRYPTION_BUSY" => return Ok(()),
            result => result?,
        };
        let Some((owner, kid)) = self.records.unpublished_group(group).await? else {
            return Ok(());
        };
        let sharing = &self.keys.sharing;
        if let Some(place) = sharing.membership(group.into(), owner.into()).await? {
            if !place.manager || !place.accepted || place.kid.as_str() != kid || place.epoch != 1 {
                return Err("pending project group changed".into());
            }
            sharing.remove(group.into()).await?;
        }
        self.records
            .forget_pending_group(group, owner, &kid)
            .await?;
        Ok(())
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
    let Some(target) = provider_write(path, request.method()) else {
        return Ok(next.run(request).await);
    };

    let credential = request
        .headers()
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(bearer)
        .ok_or(AuthError::Unauthorized)?;
    let principal = auth.verify(credential).await?;
    let ids = std::iter::once(principal.user_id.as_uuid()).chain(target);
    let guard = encryption.gate.lock(ids, true).await?;
    let response = next.run(request).await;
    if guard.release().await.is_err() {
        tracing::warn!("api.encryption.write-lock.release.failed");
    }
    Ok(response)
}

/// Match routes whose commits can invalidate keys, group access or an AI connection.
fn provider_write(path: &str, method: &Method) -> Option<Option<Uuid>> {
    if method.is_safe() {
        return None;
    }
    if path == "/api/v1/account/password/finish" {
        return Some(None);
    }
    if let Some(target) = path.strip_prefix("/api/admin/users/") {
        return target.parse().ok().map(Some);
    }
    let path = path.strip_prefix("/api/auth/")?;
    if let Some(group) = path.strip_prefix("sharing/groups/") {
        return group.split('/').next()?.parse().ok().map(Some);
    }
    match path {
        "sharing"
        | "vault"
        | "vault/rotate"
        | "vault/server"
        | "vault/start-over"
        | "opaque/password/finish" => Some(None),
        token if *method == Method::DELETE && token.starts_with("tokens/") => Some(None),
        _ => None,
    }
}
