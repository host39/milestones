//! Which key a record needs, and where the caller is allowed to store it.

use std::sync::Arc;

use milestones_core::DomainError;
use milestones_core::domains::sealed::{SealedChange, SealedService, Space, SpaceScope};
use milestones_database::DbPool;
use milestones_database::repositories::PgSealedRepository;
use milestones_middleware::HttpError;
use rsauth::{Refusal, RsAuth, SharingService, VaultService, VaultStatus, admit};
use uuid::Uuid;

use crate::admission::Queue;

/// Whole-account backup imports are admitted separately from ordinary changes.
const RESTORES: usize = 2;

pub struct Encryption {
    pub service: SealedService,
    records: Arc<PgSealedRepository>,
    keys: Keys,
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
            restores: Queue::uploads(RESTORES, "ENCRYPTION_BUSY"),
        }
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
        self.keys.sharing.remove(group.into()).await?;
        Ok(())
    }
}

pub(crate) fn refused(refusal: Refusal) -> HttpError {
    DomainError::business_rule(refusal.to_string(), refusal.code()).into()
}
