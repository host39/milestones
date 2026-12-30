//! Which key a record needs, and where the caller is allowed to store it.

use std::sync::Arc;

use axum::extract::{OriginalUri, Request, State};
use axum::http::{Method, header::AUTHORIZATION};
use axum::middleware::Next;
use axum::response::Response;
use milestones_contracts::sealed::{SavedGroupsDto, SavedRecordsDto, SpacePositionDto};
use milestones_core::DomainError;
use milestones_core::domains::sealed::{
    SealedChange, SealedService, Space, SpaceChanges, SpaceScope, VAULT_MISSING,
};
use milestones_database::DbPool;
use milestones_database::repositories::{KeyWriteGuard, KeyWrites, PgSealedRepository};
use milestones_middleware::HttpError;
use rsauth::{
    AuthError, AuthService, GroupId, JobVault, Principal, Refusal, RsAuth, SharingService,
    VaultService, VaultStatus, admit, bearer,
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
    pub(crate) auth: RsAuth,
}

pub(crate) enum SharingAsker<'a> {
    Person(&'a Principal),
    Job(&'a JobVault),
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
            auth.clone(),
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
            auth: auth.clone(),
        }
    }

    pub(crate) async fn save_sharing(
        &self,
        account: Uuid,
        asker: SharingAsker<'_>,
        rows: &SpaceChanges,
        changes: &[SealedChange],
        batch: Option<rsauth::contracts::SharingChangesRequest>,
    ) -> Result<SavedRecordsDto, HttpError> {
        authorize_sharing_write(account, &asker, rows, batch.as_ref())?;
        rows.check(account, changes, batch.is_some())?;
        for (_, member, title) in &rows.invited {
            self.service
                .check_invitation(account, member, title.as_ref())?;
        }
        let mut ids = Vec::new();
        let mut affected = Vec::new();
        let mut new_groups = Vec::new();
        let mut deleted = Vec::new();
        if let Some(batch) = &batch {
            for group in &batch.groups {
                let id = GroupId::parse(&group.id, "groups")?;
                ids.push(id);
                new_groups.extend(group.new.then_some(id.as_uuid()));
                affected.push(id.as_uuid());
            }
            for group in &batch.delete {
                let id = GroupId::parse(group, "delete")?;
                deleted.push(id);
                affected.push(id.as_uuid());
            }
        }
        ids.extend(
            changes
                .iter()
                .filter(|change| change.space != account)
                .map(|change| GroupId::from(change.space)),
        );
        ids.extend(
            rows.placed
                .iter()
                .filter_map(|(scope, _)| scope.shared())
                .map(|target| GroupId::from(target.id())),
        );
        ids.extend(
            rows.invited
                .iter()
                .map(|(space, _, _)| GroupId::from(*space)),
        );
        ids.extend(rows.removed.iter().map(|(space, _)| GroupId::from(*space)));
        ids.sort_unstable_by_key(GroupId::as_uuid);
        ids.dedup();
        ids.retain(|id| !deleted.contains(id));
        if let Some(batch) = &batch {
            check_group_edits(rows, batch)?;
        }
        let private = changes.iter().any(|change| change.space == account);
        let _guard = if private && matches!(&asker, SharingAsker::Person(_)) {
            let guard = self.gate.lock([account], false).await?;
            let status = self.require_vault(account).await?;
            for change in changes.iter().filter(|change| change.space == account) {
                admit(Some(&status), Some(&change.content.kid)).map_err(refused)?;
            }
            Some(guard)
        } else {
            None
        };
        let mut tx = self.records.begin_sharing_write().await?;
        let mut sharing = self.auth.sharing_on(&mut tx);
        let groups = if let Some(batch) = batch {
            let input = batch.into();
            let changed = match &asker {
                SharingAsker::Person(person) => sharing.change_groups(person, &input).await?,
                SharingAsker::Job(job) => sharing.change_groups_for(job, &input).await?,
            };
            Some(SavedGroupsDto {
                history: changed.history.to_string(),
                position: changed.position,
                revision: changed.revision,
            })
        } else {
            None
        };
        sharing.lock(&ids).await?;
        let places = sharing.memberships(account.into(), &ids).await?;
        if let SharingAsker::Job(job) = asker {
            let (status, _) = self.auth.check_job_on(&mut tx, job).await?;
            for change in changes.iter().filter(|change| change.space == account) {
                admit(Some(&status), Some(&change.content.kid)).map_err(refused)?;
            }
        }
        self.records.check_new_groups(&mut tx, &new_groups).await?;
        let spaces = self
            .records
            .save_sharing_rows(&mut tx, account, rows, changes, &places, &affected)
            .await?;
        tx.commit()
            .await
            .map_err(|error| DomainError::internal("api.sharing.commit.failed", error))?;
        Ok(SavedRecordsDto {
            spaces: spaces
                .into_iter()
                .map(|(id, history, seq)| SpacePositionDto { id, history, seq })
                .collect(),
            groups,
        })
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

    pub async fn remove_group(&self, group: Uuid) -> Result<(), HttpError> {
        let _guard = self.gate.lock([group], true).await?;
        self.keys.sharing.remove(&[group.into()]).await?;
        Ok(())
    }
}

pub(crate) fn refused(refusal: Refusal) -> HttpError {
    DomainError::business_rule(refusal.to_string(), refusal.code()).into()
}

fn authorize_sharing_write(
    account: Uuid,
    asker: &SharingAsker<'_>,
    rows: &SpaceChanges,
    batch: Option<&rsauth::contracts::SharingChangesRequest>,
) -> Result<(), HttpError> {
    let actor = match asker {
        SharingAsker::Person(person) => person.user_id.as_uuid(),
        SharingAsker::Job(job) => job.user().as_uuid(),
    };
    if actor != account {
        return Err(AuthError::Unauthorized.into());
    }
    if matches!(asker, SharingAsker::Job(_))
        && (!rows.invited.is_empty()
            || !rows.removed.is_empty()
            || !rows.ended.is_empty()
            || batch.is_some_and(|batch| !batch.delete.is_empty()))
    {
        return Err(HttpError::Status {
            status: axum::http::StatusCode::FORBIDDEN,
            message: "This operation needs an unlocked device.",
            code: "HOSTED_OPERATION_UNAVAILABLE",
        });
    }
    Ok(())
}

fn check_group_edits(
    rows: &SpaceChanges,
    batch: &rsauth::contracts::SharingChangesRequest,
) -> Result<(), HttpError> {
    for edit in &batch.groups {
        let group = GroupId::parse(&edit.id, "groups")?.as_uuid();
        let header = edit
            .headers
            .last()
            .map(|last| {
                serde_json::from_str::<rsauth::vault::GroupHeader>(&last.header)
                    .map_err(|_| AuthError::validation("groups", "Invalid sharing header."))
            })
            .transpose()?;
        let parent = if let Some(header) = &header {
            Some(header.parent.as_ref().map(|parent| parent.group.as_str()))
        } else {
            edit.own.as_ref().map(|slot| slot.parent.as_deref())
        };
        if let Some(parent) = parent {
            let parent = parent
                .map(|id| GroupId::parse(id, "groups").map(|group| group.as_uuid()))
                .transpose()?;
            if rows.placed.iter().any(|(scope, _)| {
                matches!(scope, SpaceScope::Project { id, goal } if *id == group && *goal != parent)
            }) {
                return Err(AuthError::SharingConflict.into());
            }
        }
        let Some(header) = header else {
            continue;
        };
        let direct = |account: &Uuid| {
            header
                .member(&account.to_string())
                .is_some_and(|member| !member.inherited)
        };
        if rows
            .invited
            .iter()
            .any(|(space, member, _)| *space == group && !direct(&member.account))
            || rows
                .removed
                .iter()
                .any(|(space, account)| *space == group && direct(account))
        {
            return Err(AuthError::SharingConflict.into());
        }
    }
    Ok(())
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
    if (path == "/api/auth/sharing/changes" && request.method() == Method::POST)
        || (path == "/api/auth/sharing/invitations" && request.method() == Method::DELETE)
    {
        return Err(AuthError::not_found("Route").into());
    }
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
        "sharing/changes"
        | "sharing"
        | "vault"
        | "vault/rotate"
        | "vault/server"
        | "vault/start-over"
        | "opaque/password/finish" => Some(None),
        route
            if *method == Method::DELETE
                && (route == "mfa/totp"
                    || route.starts_with("mfa/webauthn/")
                    || route.starts_with("tokens/")) =>
        {
            Some(None)
        }
        _ => None,
    }
}
