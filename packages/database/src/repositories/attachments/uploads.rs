//! Pending uploads share the publication lock and quota with live files.
//! Every reservation transaction is short. No connection waits on a sender.

use milestones_core::DomainResult;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::repositories::attachments::quota::{exceeded, lock_owner};
use crate::repositories::attachments::{PgAttachmentRepository, invalid, write_error};

/// Conversions need both the source and destination files until commit.
/// Keep the existing separate limits on those two representations.
#[derive(Clone, Copy)]
pub enum FilePurpose {
    Attachment,
    Sealed,
    Plain,
}

impl FilePurpose {
    fn name(self) -> &'static str {
        match self {
            Self::Attachment => "attachment",
            Self::Sealed => "sealed",
            Self::Plain => "plain",
        }
    }
}

const USED: &str = "SELECT (
    COALESCE((SELECT SUM(byte_size) FROM attachment_uploads
        WHERE owner_id=$1 AND purpose=$2 AND file_id<>$3), 0)
    + CASE WHEN $2='attachment' THEN
        COALESCE((SELECT SUM(a.byte_size) FROM attachments a
            JOIN records r USING(owner_id, id, kind)
            WHERE a.owner_id=$1 AND r.deleted_at IS NULL), 0)
      ELSE COALESCE((SELECT SUM(byte_size) FROM sealed_files
            WHERE owner_id=$1 AND plain=($2='plain')), 0)
      END
)::bigint";

pub(crate) async fn release(
    tx: &mut Transaction<'_, Postgres>,
    owner: Uuid,
    file: Uuid,
) -> DomainResult<bool> {
    lock_owner(tx, owner).await.map_err(write_error)?;
    let result = sqlx::query("DELETE FROM attachment_uploads WHERE owner_id=$1 AND file_id=$2")
        .bind(owner)
        .bind(file)
        .execute(&mut **tx)
        .await
        .map_err(write_error)?;
    Ok(result.rows_affected() != 0)
}

impl PgAttachmentRepository {
    /// Reserve exactly the announced file size or grow in bounded windows
    /// when the multipart overhead or final length is unknown.
    pub async fn reserve_upload(
        &self,
        owner: Uuid,
        file: Uuid,
        purpose: FilePurpose,
        limit: Option<u64>,
        minimum: u64,
        preferred: u64,
    ) -> DomainResult<u64> {
        let mut tx = self.pool.begin().await.map_err(write_error)?;
        lock_owner(&mut tx, owner).await.map_err(write_error)?;
        let mut bytes = preferred;
        if let Some(limit) = limit {
            let used: i64 = sqlx::query_scalar(USED)
                .bind(owner)
                .bind(purpose.name())
                .bind(file)
                .fetch_one(&mut *tx)
                .await
                .map_err(write_error)?;
            bytes = bytes.min(limit.saturating_sub(u64::try_from(used).map_err(invalid)?));
            if bytes < minimum {
                return Err(exceeded());
            }
        }
        let result = sqlx::query(
            "INSERT INTO attachment_uploads (owner_id, file_id, purpose, byte_size)
            VALUES ($1, $2, $3, $4)
            ON CONFLICT (file_id) DO UPDATE SET byte_size=EXCLUDED.byte_size
            WHERE attachment_uploads.owner_id=$1 AND attachment_uploads.purpose=$3",
        )
        .bind(owner)
        .bind(file)
        .bind(purpose.name())
        .bind(i64::try_from(bytes).map_err(invalid)?)
        .execute(&mut *tx)
        .await
        .map_err(write_error)?;
        if result.rows_affected() != 1 {
            return Err(invalid("Pending upload owner or purpose changed"));
        }
        tx.commit().await.map_err(write_error)?;
        Ok(bytes)
    }

    /// Publication deletes the row in the same transaction that creates the
    /// metadata. An ambiguous commit must never cause us to erase live bytes.
    pub async fn abandon_upload(&self, owner: Uuid, file: Uuid) -> DomainResult<bool> {
        let mut tx = self.pool.begin().await.map_err(write_error)?;
        let removed = release(&mut tx, owner, file).await?;
        tx.commit().await.map_err(write_error)?;
        Ok(removed)
    }

    pub async fn pending_uploads(&self) -> DomainResult<Vec<(Uuid, Uuid)>> {
        sqlx::query_as("SELECT owner_id, file_id FROM attachment_uploads")
            .fetch_all(&self.pool)
            .await
            .map_err(write_error)
    }
}
