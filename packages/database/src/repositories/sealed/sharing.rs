//! Application side of a write that also changes RSAuth groups.

use std::collections::{BTreeSet, HashMap};

use milestones_core::domains::sealed::{
    BackupMerge, MAX_INVITATION_TITLE, ObservedAccount, SealedChange, SealedService, Space,
    SpaceChanges, SpaceScope, conflict, history_changed,
};
use milestones_core::domains::sharing::{MAX_INVITED_AS, MAX_MEMBERS};
use milestones_core::{DomainError, DomainResult, Role};
use rsauth::{Membership, Refusal, admit};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::repositories::audit;
use crate::repositories::owner::OwnerWrite;
use crate::repositories::sealed::invitations::{invitation_place, reserve_invitation};
use crate::repositories::sealed::{
    ACCEPT, DECLINE, INVITE, LOCK_SPACES, PARENT_SPACES, PgSealedRepository, REMOVE, SPACES,
    SpaceRow, failed, id_reserved, lock_backup_identities, notify, refused, write,
};

const LOCK_OWNERS: &str = "SELECT owner_id FROM sealed_accounts
    WHERE owner_id = $1 OR owner_id IN (SELECT owner_id FROM sealed_spaces WHERE id = ANY($2))
    ORDER BY owner_id FOR UPDATE";

const INSERT_PLACEMENT: &str = "INSERT INTO sealed_spaces (id, owner_id, goal_id, kind, history)
     VALUES ($1, $2, $3, $4, $5)";

const MOVE_PLACEMENT: &str = "UPDATE sealed_spaces SET goal_id = $3
     WHERE id = $1 AND owner_id = $2 AND kind = $4 AND history = $5";

const RESERVATIONS: &str = "SELECT r.id FROM record_reservations r
    JOIN unnest($2::uuid[], $3::text[]) AS target(id, kind)
      ON r.id = target.id AND r.kind = target.kind
    WHERE r.owner_id = $1 ORDER BY r.id FOR SHARE OF r";

pub struct SharingWrite<'a> {
    pub places: &'a [Membership],
    pub affected: &'a [Uuid],
    pub archive: Option<&'a BackupMerge>,
}

impl PgSealedRepository {
    pub async fn begin_sharing_write(&self) -> DomainResult<Transaction<'static, Postgres>> {
        self.pool.begin_session_write().await
    }

    pub async fn commit_sharing_write(tx: Transaction<'_, Postgres>) -> DomainResult<()> {
        tx.commit().await.map_err(failed)
    }

    pub async fn check_new_groups(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        groups: &[Uuid],
        merging: bool,
    ) -> DomainResult<()> {
        if groups.is_empty() {
            return Ok(());
        }
        let reused: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT FROM sealed_spaces WHERE id = ANY($1))
                 OR EXISTS (SELECT FROM retired_groups WHERE id = ANY($1))",
        )
        .bind(groups)
        .fetch_one(&mut **tx)
        .await
        .map_err(failed)?;
        if reused {
            return Err(if merging { id_reserved() } else { conflict() });
        }
        Ok(())
    }

    pub async fn accept_sharing_invitation(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        account: ObservedAccount,
        space: Uuid,
    ) -> DomainResult<bool> {
        if Self::answer_on(tx, ACCEPT, account, space).await? {
            return Ok(true);
        }
        // An accepted invitation is harmless to retry.
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT FROM sealed_members
             WHERE space_id = $1 AND account_id = $2 AND accepted_at IS NOT NULL)",
        )
        .bind(space)
        .bind(account.id)
        .fetch_one(&mut **tx)
        .await
        .map_err(failed)
    }

    pub async fn decline_sharing_invitation(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        account: ObservedAccount,
        space: Uuid,
    ) -> DomainResult<bool> {
        Self::answer_on(tx, DECLINE, account, space).await
    }

    pub async fn decline_all_sharing_invitations(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        account: ObservedAccount,
    ) -> DomainResult<()> {
        Self::lock_observed(tx, account, account.id).await?;
        let owners: Vec<Uuid> = sqlx::query_scalar(
            "DELETE FROM sealed_members m USING sealed_spaces s
             WHERE m.account_id = $1 AND m.accepted_at IS NULL AND s.id = m.space_id
             RETURNING s.owner_id",
        )
        .bind(account.id)
        .fetch_all(&mut **tx)
        .await
        .map_err(failed)?;
        for owner in owners.into_iter().collect::<BTreeSet<_>>() {
            notify(tx, owner).await?;
        }
        Ok(())
    }

    pub async fn leave_sharing_space(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        account: ObservedAccount,
        space: Uuid,
    ) -> DomainResult<bool> {
        const LEAVE: &str = "DELETE FROM sealed_members m USING sealed_spaces s
             WHERE m.space_id = $1 AND m.account_id = $2 AND m.accepted_at IS NOT NULL
               AND s.id = m.space_id
             RETURNING s.owner_id";
        Self::answer_on(tx, LEAVE, account, space).await
    }

    /// The caller holds the RSAuth group locks and commits only after this succeeds.
    pub async fn save_sharing_rows(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        account: Uuid,
        rows: &SpaceChanges,
        changes: &[SealedChange],
        SharingWrite {
            places,
            affected,
            archive,
        }: SharingWrite<'_>,
    ) -> DomainResult<Vec<(Uuid, Uuid, i64)>> {
        let invited = rows.invited.iter().map(|(space, _, _)| *space);
        let removed = rows.removed.iter().map(|(space, _)| *space);
        let placed = rows
            .placed
            .iter()
            .filter_map(|(scope, _)| scope.shared().map(|target| target.id()));
        let ended = rows.ended.iter().map(|(space, _, _)| *space);
        let owned: BTreeSet<_> = affected
            .iter()
            .copied()
            .chain(invited)
            .chain(removed)
            .chain(placed)
            .chain(ended)
            .collect();
        let touched: Vec<_> = owned
            .iter()
            .copied()
            .chain(changes.iter().map(|change| change.space))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut locked = touched.clone();
        locked.push(account);
        sqlx::query(LOCK_OWNERS)
            .bind(account)
            .bind(&locked)
            .execute(&mut **tx)
            .await
            .map_err(failed)?;
        let parents: Vec<(Uuid, Uuid)> = sqlx::query_as(PARENT_SPACES)
            .bind(&locked)
            .fetch_all(&mut **tx)
            .await
            .map_err(failed)?;
        locked.extend(parents.into_iter().map(|(_, parent)| parent));
        sqlx::query(LOCK_SPACES)
            .bind(&locked)
            .execute(&mut **tx)
            .await
            .map_err(failed)?;
        let current = sharing_spaces(tx, account).await?;
        if !current
            .iter()
            .any(|space| space.id == account && space.history == rows.account_history)
        {
            return Err(history_changed());
        }
        if owned.contains(&account) {
            return Err(conflict());
        }
        let existing: Vec<(Uuid, Uuid)> =
            sqlx::query_as("SELECT id, owner_id FROM sealed_spaces WHERE id = ANY($1)")
                .bind(&locked)
                .fetch_all(&mut **tx)
                .await
                .map_err(failed)?;
        for (space, owner) in existing {
            if owner == account || !owned.contains(&space) {
                continue;
            }
            if rows
                .placed
                .iter()
                .any(|(scope, _)| scope.shared().is_some_and(|target| target.id() == space))
                || rows.ended.iter().any(|(id, _, _)| *id == space)
            {
                return Err(conflict());
            }
            if affected.contains(&space) || current.iter().any(|visible| visible.id == space) {
                return Err(DomainError::forbidden("Only the owner can change sharing."));
            }
            return Err(DomainError::not_found("Space", space.to_string()));
        }
        let places: HashMap<_, _> = places
            .iter()
            .filter(|place| place.accepted)
            .map(|place| (place.group.as_uuid(), place))
            .collect();
        for (id, history, seq) in &rows.ended {
            let space = owned_space(&current, account, *id)?;
            if space.history != *history || space.seq != *seq {
                return Err(conflict());
            }
        }
        if let Some(transfer) = archive.and_then(|merge| merge.transfer.as_ref()) {
            lock_backup_identities(tx, account, transfer).await?;
        }
        Self::place_sharing_spaces(tx, account, rows, &current, &places).await?;
        let current = sharing_spaces(tx, account).await?;
        let checked = SealedService::check_spaces(account, changes, current.clone())?;
        SealedService::check_backup_destinations(
            account,
            &checked,
            changes,
            archive.and_then(|merge| merge.transfer.as_ref()),
        )?;
        let parents: Vec<(Uuid, Uuid)> = sqlx::query_as(PARENT_SPACES)
            .bind(&touched)
            .fetch_all(&mut **tx)
            .await
            .map_err(failed)?;
        check_placed_parents(rows, &parents)?;
        for space in checked
            .iter()
            .filter(|space| space.scope != SpaceScope::Account)
        {
            let place = place_for(&places, &parents, space.id)?;
            let status = place.status();
            for change in changes.iter().filter(|change| change.space == space.id) {
                if change.private_repair && place.epoch != 0 {
                    return Err(conflict());
                }
                admit(Some(&status), Some(&change.content.kid)).map_err(refused)?;
            }
        }
        for space in &current {
            if owned.contains(&space.id)
                && let Some(place) = places.get(&space.id)
                && let Some(parent) = place.through
                && !parents.contains(&(space.id, parent.as_uuid()))
            {
                return Err(refused(Refusal::OtherKey));
            }
        }

        self.change_sharing_members(tx, account, rows, &current, &places, &parents)
            .await?;
        if !changes.is_empty()
            && write(tx, &changes.iter().collect(), Some(self.sealed_max_bytes))
                .await?
                .is_none()
        {
            return Err(conflict());
        }

        Self::end_sharing_spaces(tx, account, &rows.ended).await?;
        if !checked.iter().any(|space| space.owner == account) {
            notify(tx, account).await?;
        }
        if let Some(merge) = archive {
            audit::restore(&mut **tx, &self.sealer, account, merge.audit, "succeeded").await?;
        }
        sqlx::query_as("SELECT id, history, seq FROM sealed_spaces WHERE id = ANY($1) ORDER BY id")
            .bind(&touched)
            .fetch_all(&mut **tx)
            .await
            .map_err(failed)
    }

    async fn end_sharing_spaces(
        tx: &mut Transaction<'_, Postgres>,
        account: Uuid,
        ended: &[(Uuid, Uuid, i64)],
    ) -> DomainResult<()> {
        for (id, history, seq) in ended {
            if sqlx::query(
                "DELETE FROM sealed_spaces
                 WHERE id = $1 AND owner_id = $2 AND kind <> 'account' AND history = $3 AND seq = $4",
            )
            .bind(id).bind(account).bind(history).bind(seq).execute(&mut **tx).await
            .map_err(failed)?.rows_affected() != 1
            {
                return Err(conflict());
            }
        }
        Ok(())
    }

    /// Claim new targets in ID order and verify existing claims under the same lock.
    pub(super) async fn reserve_targets(
        tx: &mut Transaction<'_, Postgres>,
        account: Uuid,
        ids: &[Uuid],
        kinds: &[&str],
    ) -> DomainResult<bool> {
        sqlx::query(
            "INSERT INTO record_reservations (id, owner_id, kind)
             SELECT target.id, $1, target.kind
             FROM unnest($2::uuid[], $3::text[]) AS target(id, kind)
             ORDER BY target.id ON CONFLICT (id) DO NOTHING",
        )
        .bind(account)
        .bind(ids)
        .bind(kinds)
        .execute(&mut **tx)
        .await
        .map_err(failed)?;
        let reserved = sqlx::query_scalar::<_, Uuid>(RESERVATIONS)
            .bind(account)
            .bind(ids)
            .bind(kinds)
            .fetch_all(&mut **tx)
            .await
            .map_err(failed)?;
        Ok(reserved.len() == ids.len())
    }

    async fn place_sharing_spaces(
        tx: &mut Transaction<'_, Postgres>,
        account: Uuid,
        rows: &SpaceChanges,
        current: &[Space],
        places: &HashMap<Uuid, &Membership>,
    ) -> DomainResult<()> {
        if rows.placed.is_empty() {
            return Ok(());
        }
        let targets: Vec<_> = rows
            .placed
            .iter()
            .filter_map(|(scope, _)| scope.shared())
            .collect();
        let ids: Vec<_> = targets.iter().map(|target| target.id()).collect();
        let kinds: Vec<_> = targets.iter().map(|target| target.kind()).collect();
        if !Self::reserve_targets(tx, account, &ids, &kinds).await? {
            return Err(conflict());
        }
        for (scope, history) in &rows.placed {
            let target = scope.shared().ok_or_else(conflict)?;
            let id = target.id();
            let kind = target.kind();
            let goal = match scope {
                SpaceScope::Project { goal, .. } => *goal,
                _ => None,
            };
            let statement = if let Some(space) = current.iter().find(|space| space.id == id) {
                if space.history != *history
                    || !matches!(space.scope, SpaceScope::Project { .. })
                    || !matches!(scope, SpaceScope::Project { .. })
                {
                    return Err(conflict());
                }
                MOVE_PLACEMENT
            } else {
                if !places.get(&id).is_some_and(|place| place.manager) {
                    return Err(DomainError::not_found("Group", id.to_string()));
                }
                if sqlx::query_scalar("SELECT EXISTS (SELECT FROM retired_groups WHERE id = $1)")
                    .bind(id)
                    .fetch_one(&mut **tx)
                    .await
                    .map_err(failed)?
                {
                    return Err(conflict());
                }
                INSERT_PLACEMENT
            };
            if sqlx::query(statement)
                .bind(id)
                .bind(account)
                .bind(goal)
                .bind(kind)
                .bind(history)
                .execute(&mut **tx)
                .await
                .map_err(|error| {
                    if error
                        .as_database_error()
                        .is_some_and(|db| db.is_unique_violation())
                    {
                        conflict()
                    } else {
                        failed(error)
                    }
                })?
                .rows_affected()
                != 1
            {
                return Err(conflict());
            }
        }
        Ok(())
    }

    async fn change_sharing_members(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        account: Uuid,
        rows: &SpaceChanges,
        current: &[Space],
        places: &HashMap<Uuid, &Membership>,
        parents: &[(Uuid, Uuid)],
    ) -> DomainResult<()> {
        // Acquire invitation locks in recipient order even when callers use different batch orders.
        let mut invitations: Vec<_> = rows.invited.iter().collect();
        invitations.sort_unstable_by_key(|(space, member, _)| (member.account, *space));
        for (space, member) in &rows.removed {
            if owned_space(current, account, *space).is_err() {
                return Err(DomainError::not_found("Space", space.to_string()));
            }
            sqlx::query(REMOVE)
                .bind(space)
                .bind(member)
                .execute(&mut **tx)
                .await
                .map_err(failed)?;
        }
        for (id, member, title) in invitations {
            if owned_space(current, account, *id).is_err() {
                return Err(DomainError::not_found("Space", id.to_string()));
            }
            let length = member.invited_as.chars().count();
            if member.role == Role::Owner
                || length == 0
                || length > MAX_INVITED_AS
                || title
                    .as_ref()
                    .is_some_and(|title| title.data.len() > MAX_INVITATION_TITLE)
            {
                return Err(
                    DomainError::validation("Check the invitation details.").with_field("invited")
                );
            }
            if let Some(title) = title {
                let status = place_for(places, parents, *id)?.status();
                admit(Some(&status), Some(&title.kid)).map_err(refused)?;
            }
            let initialized: bool = sqlx::query_scalar(crate::repositories::sealed::IS_ENCRYPTED)
                .bind(member.account)
                .fetch_one(&mut **tx)
                .await
                .map_err(failed)?;
            if !initialized {
                return Err(DomainError::business_rule(
                    "This person must sign in before they can open a shared space.",
                    "MEMBER_KEY_UNAVAILABLE",
                ));
            }
            let count: i64 =
                sqlx::query_scalar("SELECT count(*) FROM sealed_members WHERE space_id = $1")
                    .bind(id)
                    .fetch_one(&mut **tx)
                    .await
                    .map_err(failed)?;
            if count >= MAX_MEMBERS as i64 {
                return Err(DomainError::business_rule(
                    format!("You can share this with at most {MAX_MEMBERS} people."),
                    "TOO_MANY_MEMBERS",
                ));
            }
            reserve_invitation(tx, member.account).await?;
            let handle = self.sealer.seal(
                &invitation_place(*id, member.account),
                member.invited_as.as_bytes(),
            );
            if sqlx::query(INVITE)
                .bind(id)
                .bind(member.account)
                .bind(member.role.as_str())
                .bind(handle)
                .bind(title.as_ref().map(|title| &title.kid))
                .bind(title.as_ref().map(|title| &title.data))
                .bind(account)
                .execute(&mut **tx)
                .await
                .map_err(failed)?
                .rows_affected()
                != 1
            {
                return Err(DomainError::business_rule(
                    "This person is a member or invited already.",
                    "ALREADY_MEMBER",
                ));
            }
        }
        Ok(())
    }
}

async fn sharing_spaces(
    tx: &mut Transaction<'_, Postgres>,
    account: Uuid,
) -> DomainResult<Vec<Space>> {
    sqlx::query_as::<_, SpaceRow>(SPACES)
        .bind(account)
        .fetch_all(&mut **tx)
        .await
        .map_err(failed)?
        .into_iter()
        .map(Space::try_from)
        .collect()
}

fn check_placed_parents(rows: &SpaceChanges, parents: &[(Uuid, Uuid)]) -> DomainResult<()> {
    // A goal can be placed in the same batch as its projects. Require its
    // same-owner link even when the caller has a direct seat in the project.
    for (scope, _) in &rows.placed {
        if let SpaceScope::Project {
            id,
            goal: Some(goal),
        } = scope
            && (!parents.contains(&(*id, *goal))
                || rows.ended.iter().any(|(ended, _, _)| ended == goal))
        {
            return Err(conflict());
        }
    }
    Ok(())
}

fn owned_space(current: &[Space], owner: Uuid, id: Uuid) -> DomainResult<&Space> {
    current
        .iter()
        .find(|space| space.id == id && space.owner == owner && space.scope != SpaceScope::Account)
        .ok_or_else(conflict)
}

fn place_for<'a>(
    places: &HashMap<Uuid, &'a Membership>,
    parents: &[(Uuid, Uuid)],
    id: Uuid,
) -> DomainResult<&'a Membership> {
    let place = places.get(&id).ok_or_else(|| refused(Refusal::OtherKey))?;
    if let Some(parent) = place.through
        && !parents.contains(&(id, parent.as_uuid()))
    {
        return Err(refused(Refusal::OtherKey));
    }
    Ok(place)
}
