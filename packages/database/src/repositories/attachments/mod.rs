//! Storage and reconciliation for immutable ciphertext files.

mod quota;
mod uploads;

use milestones_core::{DomainError, DomainResult};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

pub use crate::repositories::attachments::quota::ATTACHMENT_QUOTA_EXCEEDED;
pub(super) use crate::repositories::attachments::quota::exceeded;
pub(super) use crate::repositories::attachments::uploads::release;
use crate::repositories::sealed::retire_files;

#[derive(Clone, Debug)]
pub struct PgAttachmentRepository {
    pool: PgPool,
}

fn invalid(error: impl Into<milestones_core::BoxError>) -> DomainError {
    DomainError::internal("database.attachments.row.invalid", error)
}

fn write_error(error: sqlx::Error) -> DomainError {
    DomainError::internal("database.attachments.write.failed", error)
}

// Dedicated namespace for attachment metadata publication and orphan collection.
pub(crate) const LOCK_CLASS: i32 = i32::from_be_bytes(*b"matt");

pub(super) async fn lock_file(tx: &mut Transaction<'_, Postgres>, id: Uuid) -> DomainResult<()> {
    sqlx::query("SELECT pg_advisory_xact_lock($1, hashtext($2::uuid::text))")
        .bind(LOCK_CLASS)
        .bind(id)
        .execute(&mut **tx)
        .await
        .map_err(write_error)?;
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AttachmentState {
    Live { owner: Uuid, size: u64 },
    Missing,
}

impl PgAttachmentRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub async fn storage_id(&self) -> DomainResult<Uuid> {
        sqlx::query_scalar("SELECT id FROM attachment_storage")
            .fetch_one(&self.pool)
            .await
            .map_err(|error| DomainError::internal("database.attachments.identity.failed", error))
    }

    /// The directory lock excludes another writer on this root. The singleton
    /// prevents different local roots from processing the same retirement queue.
    pub async fn bind_root(&self, installation: Uuid, root: Uuid) -> DomainResult<()> {
        let updated = sqlx::query(
            "UPDATE attachment_storage SET root_id = $2
             WHERE id = $1 AND (root_id IS NULL OR root_id = $2)",
        )
        .bind(installation)
        .bind(root)
        .execute(&self.pool)
        .await
        .map_err(write_error)?;
        if updated.rows_affected() != 1 {
            return Err(DomainError::internal(
                "database.attachments.root.conflict",
                "This installation already uses another storage directory.",
            ));
        }
        Ok(())
    }

    /// The caller holds the root's reconciliation gate. Retired IDs cannot be
    /// reused by additive restore because their public identities stay reserved.
    pub async fn retire_unused_files(&self) -> DomainResult<()> {
        retire_files(&self.pool).await
    }

    pub async fn retired_files(&self, storage: Uuid) -> DomainResult<Vec<(Uuid, Uuid)>> {
        sqlx::query_as(
            "SELECT owner_id, file_id FROM retired_attachments retired
            WHERE EXISTS (SELECT FROM attachment_storage WHERE id=$1)
            AND NOT EXISTS (SELECT FROM sealed_files WHERE id=retired.file_id)
            ORDER BY file_id LIMIT 256",
        )
        .bind(storage)
        .fetch_all(&self.pool)
        .await
        .map_err(write_error)
    }

    pub async fn forget_retired(&self, files: &[Uuid]) -> DomainResult<()> {
        sqlx::query("DELETE FROM retired_attachments WHERE file_id=ANY($1)")
            .bind(files)
            .execute(&self.pool)
            .await
            .map_err(write_error)?;
        Ok(())
    }

    /// The local store excludes active uploads before calling this. A cancelled request
    /// or process can still have a COMMIT pending on the server. Skip those IDs and take
    /// a fresh snapshot *after* acquiring each batch's locks. These are immutable
    /// physical file IDs, not the logical attachment IDs used by callers.
    pub async fn file_states(
        &self,
        storage_id: Uuid,
        ids: &[Uuid],
    ) -> DomainResult<Vec<(Uuid, AttachmentState)>> {
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL READ COMMITTED")
            .await
            .map_err(write_error)?;
        let locked = sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM unnest($1::uuid[]) AS files(id)
             WHERE pg_try_advisory_xact_lock($2, hashtext(id::text))",
        )
        .bind(ids)
        .bind(LOCK_CLASS)
        .fetch_all(&mut *tx)
        .await
        .map_err(write_error)?;
        let rows = sqlx::query_as::<_, (Uuid, Option<Uuid>, Option<i64>)>(
            "SELECT files.id, s.owner_id, s.byte_size
             FROM unnest($1::uuid[]) AS files(id)
             LEFT JOIN sealed_files s ON s.id = files.id
             WHERE EXISTS (SELECT 1 FROM attachment_storage WHERE id = $2)",
        )
        .bind(&locked)
        .bind(storage_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(write_error)?;
        tx.commit().await.map_err(write_error)?;
        if rows.len() != locked.len() {
            return Err(DomainError::internal(
                "database.attachments.identity.changed",
                "Storage identity mismatch",
            ));
        }
        Ok(rows
            .into_iter()
            .map(|(id, owner, size)| {
                (
                    id,
                    match (owner, size) {
                        (Some(owner), Some(size)) => AttachmentState::Live {
                            owner,
                            size: size as u64,
                        },
                        _ => AttachmentState::Missing,
                    },
                )
            })
            .collect())
    }
}
