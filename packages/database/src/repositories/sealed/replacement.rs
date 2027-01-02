//! Replacing an account's own snapshot and removing its outgoing shares commit together.

use std::collections::{BTreeMap, HashMap, HashSet};

use milestones_core::domains::sealed::{
    BackupAudit, BackupReplacement, SealedChange, SpaceScope, replacement_conflict,
};
use milestones_core::{DomainError, DomainResult};
use rsauth::{Membership, Refusal, admit};
use sqlx::{PgExecutor, Postgres, Transaction};
use uuid::Uuid;

use crate::repositories::audit;
use crate::repositories::sealed::{Columns, PgSealedRepository, failed, refused, write};

const POSITION: &str = "SELECT s.id, s.history, s.seq, COALESCE(c.revision, 0)
     FROM sealed_spaces s
     LEFT JOIN owner_changes c ON c.owner_id=s.owner_id WHERE s.owner_id=$1
     ORDER BY s.id LIMIT $2";
const OLD_FILES: &str = "SELECT DISTINCT r.file_id FROM sealed_records r
     JOIN sealed_spaces s ON s.id=r.space_id WHERE s.owner_id=$1 AND r.file_id IS NOT NULL";
const OLD_MEMBERS: &str = "SELECT DISTINCT m.account_id FROM sealed_members m
     JOIN sealed_spaces s ON s.id=m.space_id WHERE s.owner_id=$1 ORDER BY m.account_id";
const NOTIFY_AFFECTED: &str = "INSERT INTO owner_changes (owner_id, revision)
    SELECT DISTINCT id, 1 FROM unnest($1::uuid[]) AS owners(id) ORDER BY id
    ON CONFLICT (owner_id) DO UPDATE SET revision=owner_changes.revision+1";

pub(super) async fn position<'e>(
    executor: impl PgExecutor<'e>,
    account: Uuid,
) -> DomainResult<BackupReplacement> {
    let rows = sqlx::query_as::<_, (Uuid, Uuid, i64, i64)>(POSITION)
        .bind(account)
        .bind(milestones_core::MAX_BACKUP_ROWS as i64 + 1)
        .fetch_all(executor)
        .await
        .map_err(failed)?;
    let (_, _, _, owned_revision) = rows.first().ok_or_else(replacement_conflict)?;
    let snapshot = BackupReplacement {
        owned_revision: *owned_revision,
        spaces: rows
            .into_iter()
            .map(|(id, history, seq, _)| (id, history, seq))
            .collect(),
    };
    snapshot.check(account)?;
    Ok(snapshot)
}

/// The requested spaces and the caller's places under the transaction's group locks.
#[derive(Default)]
pub struct ReplacementLayout<'a> {
    pub placements: &'a [(SpaceScope, Uuid)],
    pub places: &'a [Membership],
}

impl PgSealedRepository {
    /// Under the provider locks, an unchanged private group must keep its placement
    /// and have neither members nor pending invitations, including through a goal.
    pub async fn check_private_placements(
        tx: &mut Transaction<'_, Postgres>,
        account: Uuid,
        unchanged: &BTreeMap<Uuid, Option<Uuid>>,
    ) -> DomainResult<()> {
        let (ids, parents): (Vec<_>, Vec<_>) =
            unchanged.iter().map(|(&id, &parent)| (id, parent)).unzip();
        let invalid: bool = sqlx::query_scalar(
            "SELECT EXISTS (
                SELECT FROM unnest($2::uuid[], $3::uuid[]) AS kept(id, goal_id)
                LEFT JOIN sealed_spaces s ON s.id=kept.id AND s.owner_id=$1
                WHERE s.id IS NULL OR s.goal_id IS DISTINCT FROM kept.goal_id
                   OR EXISTS (SELECT FROM sealed_members m WHERE m.space_id IN (s.id, s.goal_id))
            )",
        )
        .bind(account)
        .bind(ids)
        .bind(parents)
        .fetch_one(&mut **tx)
        .await
        .map_err(failed)?;
        if invalid {
            return Err(replacement_conflict());
        }
        Ok(())
    }

    /// The caller checked the proposed layout and applied group changes in this transaction.
    /// Keep its locks until the new snapshot and the success audit commit together.
    pub async fn replace_sharing_snapshot(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        account: Uuid,
        expected: &BackupReplacement,
        changes: &[SealedChange],
        archive: BackupAudit,
        layout: ReplacementLayout<'_>,
    ) -> DomainResult<Vec<(Uuid, Uuid, i64)>> {
        let columns: Columns<'_> = changes.iter().collect();
        let old_files = reset_snapshot(tx, account, expected, &columns).await?;
        layout.place(tx, account, expected, changes).await?;
        let positions = if changes.is_empty() {
            Vec::new()
        } else {
            write(tx, &columns, Some(self.sealed_max_bytes))
                .await?
                .ok_or_else(replacement_conflict)?
        };

        sqlx::query(
            "DELETE FROM sealed_files f WHERE owner_id=$1 AND id=ANY($2)
            AND NOT EXISTS (SELECT FROM sealed_records r WHERE r.file_id=f.id)",
        )
        .bind(account)
        .bind(&old_files)
        .execute(&mut **tx)
        .await
        .map_err(failed)?;
        audit::restore(&mut **tx, &self.sealer, account, archive, "succeeded").await?;
        Ok(positions
            .into_iter()
            .map(|space| (space.id, space.history, space.seq))
            .collect())
    }
}

async fn reset_snapshot(
    tx: &mut Transaction<'_, Postgres>,
    account: Uuid,
    expected: &BackupReplacement,
    columns: &Columns<'_>,
) -> DomainResult<Vec<Uuid>> {
    // The feed position is allocated by inserts and updates. Serialize their allocation
    // with ordinary writes for the same owner so a committed cursor misses no changes.
    sqlx::query("SELECT owner_id FROM sealed_accounts WHERE owner_id=$1 FOR UPDATE")
        .bind(account)
        .fetch_one(&mut **tx)
        .await
        .map_err(failed)?;

    let ids: Vec<_> = expected.spaces.iter().map(|space| space.0).collect();
    // Lock the private and outgoing spaces in the same order used for ordinary writes.
    // A fresh query after the lock also detects spaces added by a concurrent owner device.
    sqlx::query(
        "SELECT id FROM sealed_spaces WHERE owner_id=$1 AND id=ANY($2) ORDER BY id FOR UPDATE",
    )
    .bind(account)
    .bind(&ids)
    .execute(&mut **tx)
    .await
    .map_err(failed)?;
    if &position(&mut **tx, account).await? != expected {
        return Err(replacement_conflict());
    }

    let old_files: Vec<Uuid> = sqlx::query_scalar(OLD_FILES)
        .bind(account)
        .fetch_all(&mut **tx)
        .await
        .map_err(failed)?;
    let mut affected: Vec<Uuid> = sqlx::query_scalar(OLD_MEMBERS)
        .bind(account)
        .fetch_all(&mut **tx)
        .await
        .map_err(failed)?;
    affected.push(account);
    sqlx::query(NOTIFY_AFFECTED)
        .bind(affected)
        .execute(&mut **tx)
        .await
        .map_err(failed)?;

    // A copy in a new space cannot stand in for a private feed marker.
    let missing: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM sealed_records r WHERE r.space_id=$1 AND NOT r.removed
         AND NOT EXISTS (SELECT FROM unnest($2::text[], $3::uuid[], $4::uuid[]) AS c(kind,id,space_id)
           WHERE c.space_id=$1 AND (c.kind,c.id)=(r.kind,r.id)))",
    )
    .bind(account)
    .bind(&columns.kinds)
    .bind(&columns.ids)
    .bind(&columns.spaces)
    .fetch_one(&mut **tx)
    .await
    .map_err(failed)?;
    if missing {
        return Err(replacement_conflict());
    }
    for statement in [
        // Incoming shares belong to other owners.
        "DELETE FROM sealed_spaces WHERE owner_id=$1 AND id<>$1",
        // No old cached prefix belongs to the new workspace. Other devices cannot replay it.
        "UPDATE sealed_spaces SET previous_history=history, history=gen_random_uuid(),
         restore_seq=0 WHERE id=$1",
    ] {
        sqlx::query(statement)
            .bind(account)
            .execute(&mut **tx)
            .await
            .map_err(failed)?;
    }
    Ok(old_files)
}

impl ReplacementLayout<'_> {
    async fn place(
        self,
        tx: &mut Transaction<'_, Postgres>,
        account: Uuid,
        expected: &BackupReplacement,
        changes: &[SealedChange],
    ) -> DomainResult<()> {
        let managed: HashMap<_, _> = self
            .places
            .iter()
            .filter(|place| place.accepted && place.manager)
            .map(|place| (place.group.as_uuid(), place))
            .collect();
        let mut ids = Vec::new();
        let mut kinds = Vec::new();
        let mut parents = Vec::new();
        let mut histories = Vec::new();
        let mut previous = Vec::new();
        let mut goals = HashSet::new();
        let mut statuses = HashMap::new();
        for &(scope, history) in self.placements {
            let target = scope.shared().ok_or_else(replacement_conflict)?;
            let id = target.id();
            let place = managed
                .get(&id)
                .ok_or_else(|| DomainError::not_found("Group", id.to_string()))?;
            let goal = match scope {
                SpaceScope::Project { goal, .. } => goal,
                _ => {
                    goals.insert(id);
                    None
                }
            };
            if place
                .through
                .is_some_and(|parent| Some(parent.as_uuid()) != goal)
            {
                return Err(refused(Refusal::OtherKey));
            }
            statuses.insert(id, place.status());
            ids.push(id);
            kinds.push(target.kind());
            parents.push(goal);
            histories.push(history);
            let old = expected
                .spaces
                .binary_search_by_key(&id, |space| space.0)
                .ok()
                .map(|index| expected.spaces[index].1);
            if old == Some(history) {
                return Err(replacement_conflict());
            }
            previous.push(old);
        }
        if !ids.is_empty() {
            if parents.iter().flatten().any(|goal| !goals.contains(goal))
                || !PgSealedRepository::reserve_targets(tx, account, &ids, &kinds).await?
            {
                return Err(replacement_conflict());
            }
            let inserted = sqlx::query(
                "INSERT INTO sealed_spaces (id, owner_id, kind, goal_id, history, previous_history)
                 SELECT p.id, $1, p.kind, p.goal_id, p.history, p.previous_history
                 FROM unnest($2::uuid[], $3::text[], $4::uuid[], $5::uuid[], $6::uuid[])
                    AS p(id,kind,goal_id,history,previous_history)
                 WHERE NOT EXISTS (SELECT FROM retired_groups r WHERE r.id=p.id)
                 ORDER BY (p.kind = 'project'), p.id ON CONFLICT (id) DO NOTHING",
            )
            .bind(account)
            .bind(&ids)
            .bind(&kinds)
            .bind(&parents)
            .bind(&histories)
            .bind(&previous)
            .execute(&mut **tx)
            .await
            .map_err(failed)?;
            if inserted.rows_affected() != ids.len() as u64 {
                return Err(replacement_conflict());
            }
        }
        for change in changes.iter().filter(|change| change.space != account) {
            let status = statuses
                .get(&change.space)
                .ok_or_else(|| refused(Refusal::OtherKey))?;
            admit(Some(status), Some(&change.content.kid)).map_err(refused)?;
        }
        Ok(())
    }
}
