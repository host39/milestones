use milestones_core::{DomainError, DomainResult};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

pub const ATTACHMENT_QUOTA_EXCEEDED: &str = "ATTACHMENT_QUOTA_EXCEEDED";

fn failed(error: impl Into<milestones_core::BoxError>) -> DomainError {
    DomainError::internal("database.attachments.quota.failed", error)
}

pub(crate) fn exceeded() -> DomainError {
    DomainError::business_rule(
        "This upload would exceed your attachment storage limit.",
        ATTACHMENT_QUOTA_EXCEEDED,
    )
}

/// Called immediately after begin_write, before graph, project or file locks.
/// Only growth needs admission. Concurrent tombstoning can only free space.
pub(crate) trait AttachmentQuota {
    async fn check_quota(
        &mut self,
        owner: Uuid,
        limit: u64,
        incoming: u64,
        previous: Option<Uuid>,
    ) -> DomainResult<()>;
}

pub(super) async fn lock_owner(
    tx: &mut Transaction<'_, Postgres>,
    owner: Uuid,
) -> sqlx::Result<()> {
    // The next READ COMMITTED statement sees the previous holder's commit.
    sqlx::query("SELECT pg_advisory_xact_lock($1, hashtext($2::uuid::text))")
        .bind(i32::from_be_bytes(*b"mquo"))
        .bind(owner)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

impl AttachmentQuota for Transaction<'_, Postgres> {
    async fn check_quota(
        &mut self,
        owner: Uuid,
        limit: u64,
        incoming: u64,
        previous: Option<Uuid>,
    ) -> DomainResult<()> {
        lock_owner(self, owner).await.map_err(failed)?;
        let old = if let Some(id) = previous {
            sqlx::query_scalar::<_, i64>(
                "SELECT a.byte_size FROM attachments a
                JOIN records r USING (owner_id,id,kind)
                WHERE a.owner_id=$1 AND a.id=$2 AND r.deleted_at IS NULL",
            )
            .bind(owner)
            .bind(id)
            .fetch_optional(&mut **self)
            .await
            .map_err(failed)?
            .unwrap_or(0)
        } else {
            0
        };
        let old = u64::try_from(old).map_err(failed)?;
        if incoming <= old {
            return Ok(());
        }
        let growth = incoming - old;
        // SUM returns a numeric. The cast rejects values above the bigint limit.
        let used = sqlx::query_scalar::<_, i64>(
            "SELECT CAST(COALESCE(SUM(a.byte_size),0) +
                COALESCE((SELECT SUM(byte_size) FROM attachment_uploads
                    WHERE owner_id=$1 AND purpose='attachment'),0) AS BIGINT)
            FROM attachments a JOIN records r USING (owner_id,id,kind)
            WHERE a.owner_id=$1 AND r.deleted_at IS NULL",
        )
        .bind(owner)
        .fetch_one(&mut **self)
        .await
        .map_err(failed)?;
        let used = u64::try_from(used).map_err(failed)?;
        if used.checked_add(growth).is_none_or(|total| total > limit) {
            return Err(exceeded());
        }
        Ok(())
    }
}
