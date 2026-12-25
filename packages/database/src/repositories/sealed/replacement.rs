//! Replacing an account's own snapshot and removing its outgoing shares commit together.

use milestones_core::DomainResult;
use milestones_core::domains::sealed::{BackupReplacement, SealedChange, replacement_conflict};
use sqlx::{PgExecutor, Postgres, Transaction};
use uuid::Uuid;

use crate::repositories::owner::OwnerWrite;
use crate::repositories::sealed::{Columns, PgSealedRepository, failed, write};

const POSITION: &str = "SELECT s.id, s.history, s.seq, v.kid, COALESCE(c.revision, 0)
     FROM sealed_spaces s JOIN auth.vaults v ON v.user_id=s.owner_id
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
    let rows = sqlx::query_as::<_, (Uuid, Uuid, i64, String, i64)>(POSITION)
        .bind(account)
        .bind(milestones_core::MAX_BACKUP_ROWS as i64 + 1)
        .fetch_all(executor)
        .await
        .map_err(failed)?;
    let (_, _, _, key_id, owned_revision) = rows.first().ok_or_else(replacement_conflict)?;
    let snapshot = BackupReplacement {
        key_id: key_id.clone(),
        owned_revision: *owned_revision,
        spaces: rows
            .into_iter()
            .map(|(id, history, seq, _, _)| (id, history, seq))
            .collect(),
    };
    snapshot.check(account)?;
    Ok(snapshot)
}

impl PgSealedRepository {
    pub(super) async fn replace_snapshot(
        &self,
        account: Uuid,
        expected: &BackupReplacement,
        changes: &[SealedChange],
    ) -> DomainResult<()> {
        let mut tx = self.pool.begin_session_write().await?;
        let key: Option<String> =
            sqlx::query_scalar("SELECT kid FROM auth.vaults WHERE user_id=$1 FOR SHARE")
                .bind(account)
                .fetch_optional(&mut *tx)
                .await
                .map_err(failed)?;
        if key.as_deref() != Some(expected.key_id.as_str()) {
            return Err(replacement_conflict());
        }
        // The feed position is allocated by inserts and updates. Serialize their allocation
        // with ordinary writes for the same owner so a committed cursor misses no changes.
        sqlx::query("SELECT owner_id FROM sealed_accounts WHERE owner_id=$1 FOR UPDATE")
            .bind(account)
            .fetch_one(&mut *tx)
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
        .execute(&mut *tx)
        .await
        .map_err(failed)?;
        if &position(&mut *tx, account).await? != expected {
            return Err(replacement_conflict());
        }

        let old_files: Vec<Uuid> = sqlx::query_scalar(OLD_FILES)
            .bind(account)
            .fetch_all(&mut *tx)
            .await
            .map_err(failed)?;
        let mut affected: Vec<Uuid> = sqlx::query_scalar(OLD_MEMBERS)
            .bind(account)
            .fetch_all(&mut *tx)
            .await
            .map_err(failed)?;
        affected.push(account);
        sqlx::query(NOTIFY_AFFECTED)
            .bind(affected)
            .execute(&mut *tx)
            .await
            .map_err(failed)?;

        let columns: Columns<'_> = changes.iter().collect();
        let missing: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM sealed_records r WHERE r.space_id=$1 AND NOT r.removed
             AND NOT EXISTS (SELECT FROM unnest($2::text[], $3::uuid[]) AS c(kind,id)
               WHERE (c.kind,c.id)=(r.kind,r.id)))",
        )
        .bind(account)
        .bind(&columns.kinds)
        .bind(&columns.ids)
        .fetch_one(&mut *tx)
        .await
        .map_err(failed)?;
        if missing {
            return Err(replacement_conflict());
        }
        reset(&mut tx, account).await?;
        if !changes.is_empty() && !write(&mut tx, &columns, Some(self.sealed_max_bytes)).await? {
            return Err(replacement_conflict());
        }

        sqlx::query(
            "DELETE FROM sealed_files f WHERE owner_id=$1 AND id=ANY($2)
            AND NOT EXISTS (SELECT FROM sealed_records r WHERE r.file_id=f.id)",
        )
        .bind(account)
        .bind(&old_files)
        .execute(&mut *tx)
        .await
        .map_err(failed)?;
        tx.commit().await.map_err(failed)?;
        Ok(())
    }
}

async fn reset(tx: &mut Transaction<'_, Postgres>, account: Uuid) -> DomainResult<()> {
    for statement in [
        // The space trigger queues group retirement. Incoming shares belong to other owners.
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
    Ok(())
}
