use std::collections::{BTreeMap, BTreeSet};

use axum::http::StatusCode;
use milestones_contracts::sealed::{SavedGroupsDto, SavedRecordsDto, SpacePositionDto};
use milestones_core::DomainError;
use milestones_core::domains::sealed::{
    BackupAudit, BackupReplacement, SealedChange, SealedService, SpaceScope, replacement_conflict,
};
use milestones_database::repositories::{PgSealedRepository, ReplacementLayout};
use milestones_middleware::HttpError;
use rsauth::contracts::SharingChangesRequest;
use rsauth::vault::GroupHeader;
use rsauth::{AuthError, GroupId, Principal, admit};
use uuid::Uuid;

use crate::sealed::{Encryption, refused};

pub(crate) struct ReplaceSnapshot<'a> {
    pub account: Uuid,
    pub principal: Option<&'a Principal>,
    pub expected: &'a BackupReplacement,
    pub key_id: &'a str,
    pub changes: &'a [SealedChange],
    pub placements: &'a [(SpaceScope, Uuid)],
    pub groups: Option<SharingChangesRequest>,
    pub audit: BackupAudit,
}

impl Encryption {
    pub(crate) async fn replace_snapshot(
        &self,
        ReplaceSnapshot {
            account,
            principal,
            expected,
            key_id,
            changes,
            placements,
            groups,
            audit,
        }: ReplaceSnapshot<'_>,
    ) -> Result<SavedRecordsDto, HttpError> {
        SealedService::check_replacement(account, expected, changes, placements)?;
        let actor = (groups.is_some() || !placements.is_empty())
            .then(|| replacement_actor(account, principal))
            .transpose()?;
        let unchanged = check_groups(account, expected, placements, groups.as_ref())?;

        let _guard = self.guard_records(account).await?;
        let status = self.require_vault(account).await?;
        if status.kid.to_string() != key_id {
            return Err(replacement_conflict().into());
        }
        for change in changes.iter().filter(|change| change.space == account) {
            admit(Some(&status), Some(&change.content.kid)).map_err(refused)?;
        }

        let mut tx = self.records.begin_sharing_write().await?;
        let mut sharing = self.auth.sharing_on(&mut tx);
        let groups = if let (Some(actor), Some(groups)) = (actor, groups) {
            let changed = sharing.change_groups(actor, &groups.into()).await?;
            Some(SavedGroupsDto {
                history: changed.history.to_string(),
                position: changed.position,
                revision: changed.revision,
            })
        } else {
            None
        };
        let ids: Vec<_> = placements
            .iter()
            .filter_map(|(scope, _)| scope.shared().map(|target| GroupId::from(target.id())))
            .collect();
        sharing.lock(&ids).await?;
        let places = sharing.memberships(account.into(), &ids).await?;
        if !unchanged.is_empty() {
            // RSAuth private groups have no grants. The first signed header starts at epoch one.
            if places
                .iter()
                .any(|place| unchanged.contains_key(&place.group.as_uuid()) && place.epoch != 0)
            {
                return Err(replacement_conflict().into());
            }
            PgSealedRepository::check_private_placements(&mut tx, account, &unchanged).await?;
        }
        let saved = self
            .records
            .replace_sharing_snapshot(
                &mut tx,
                account,
                expected,
                changes,
                audit,
                ReplacementLayout {
                    placements,
                    places: &places,
                },
            )
            .await?;
        PgSealedRepository::commit_sharing_write(tx).await?;
        let spaces = if placements.is_empty() {
            Vec::new()
        } else {
            saved
                .into_iter()
                .map(|(id, history, seq)| SpacePositionDto { id, history, seq })
                .collect()
        };
        Ok(SavedRecordsDto { spaces, groups })
    }
}

fn replacement_actor(
    account: Uuid,
    principal: Option<&Principal>,
) -> Result<&Principal, HttpError> {
    let actor = principal.ok_or(HttpError::Status {
        status: StatusCode::FORBIDDEN,
        message: "This operation needs an unlocked device.",
        code: "HOSTED_OPERATION_UNAVAILABLE",
    })?;
    if actor.user_id.as_uuid() != account {
        return Err(AuthError::Unauthorized.into());
    }
    Ok(actor)
}

fn check_groups(
    account: Uuid,
    expected: &BackupReplacement,
    placements: &[(SpaceScope, Uuid)],
    batch: Option<&SharingChangesRequest>,
) -> Result<BTreeMap<Uuid, Option<Uuid>>, HttpError> {
    let mut outgoing: BTreeSet<_> = expected
        .spaces
        .iter()
        .filter_map(|(id, _, _)| (*id != account).then_some(*id))
        .collect();
    let mut placed: BTreeMap<_, _> = placements
        .iter()
        .filter_map(|(scope, _)| {
            let target = scope.shared()?;
            let parent = match scope {
                SpaceScope::Project { goal, .. } => *goal,
                _ => None,
            };
            Some((target.id(), parent))
        })
        .collect();

    if let Some(batch) = batch {
        for id in &batch.delete {
            let id = GroupId::parse(id, "delete")?.as_uuid();
            if placed.contains_key(&id) || !outgoing.remove(&id) {
                return Err(AuthError::SharingConflict.into());
            }
        }
        for edit in &batch.groups {
            let id = GroupId::parse(&edit.id, "groups")?.as_uuid();
            let parent = placed.remove(&id);
            let ended = outgoing.remove(&id);
            if parent.is_none() && !ended {
                return Err(AuthError::SharingConflict.into());
            }
            check_owner_only(account, edit, parent.flatten())?;
        }
    }
    if outgoing.iter().any(|id| !placed.contains_key(id)) {
        return Err(replacement_conflict().into());
    }
    if let Some(id) = placed.keys().find(|id| !outgoing.contains(*id)) {
        return Err(DomainError::not_found("Group", id.to_string()).into());
    }
    Ok(placed)
}

fn check_owner_only(
    account: Uuid,
    edit: &rsauth::contracts::SharingGroupChange,
    parent: Option<Uuid>,
) -> Result<(), HttpError> {
    let actor = account.to_string();
    let actual = if let Some(own) = &edit.own {
        own.parent
            .as_deref()
            .map(|id| GroupId::parse(id, "groups"))
            .transpose()?
    } else {
        let signed = edit.headers.last().ok_or(AuthError::SharingConflict)?;
        let header = serde_json::from_str::<GroupHeader>(&signed.header)
            .map_err(|_| AuthError::validation("groups", "Invalid sharing header."))?;
        if header.members.len() != 1
            || !header
                .member(&actor)
                .is_some_and(|member| member.manager && (!member.inherited || parent.is_some()))
        {
            return Err(AuthError::SharingConflict.into());
        }
        header
            .parent
            .as_ref()
            .map(|value| GroupId::parse(&value.group, "groups"))
            .transpose()?
    };
    if actual.map(|id| id.as_uuid()) != parent {
        return Err(AuthError::SharingConflict.into());
    }
    Ok(())
}
