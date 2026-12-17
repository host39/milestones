//! Attachment metadata never owns file bytes. Lock the live project before checking
//! the work path. Project and work deletions already hold a conflicting record lock
//! through their descendant cascades. SQLite reserves its writer before either read.

mod quota;
mod sql;

use async_trait::async_trait;
use jiff::Timestamp;
use milestones_core::{
    Attachment, AttachmentFields, AttachmentRepository, AttachmentTarget, DomainError,
    DomainResult, Edit, PaginatedResult, PaginationOptions, Record, WorkScope,
};
use sqlx::{Pool, Postgres, Sqlite, Transaction};
use uuid::Uuid;

pub use crate::repositories::attachments::quota::ATTACHMENT_QUOTA_EXCEEDED;
pub(super) use crate::repositories::attachments::quota::AttachmentQuota;
use crate::repositories::owner::OwnerWrite;
use crate::repositories::record::{stale, validate_create, validate_save};
use crate::repositories::work_scope::{TARGET, scoped};

#[derive(sqlx::FromRow)]
struct AttachmentRow {
    id: Uuid,
    file_id: Uuid,
    owner_id: Uuid,
    created_at: i64,
    updated_at: i64,
    revision: i64,
    file_name: String,
    media_type: String,
    byte_size: i64,
}

fn invalid(error: impl Into<milestones_core::BoxError>) -> DomainError {
    DomainError::internal("database.attachments.row.invalid", error)
}

impl AttachmentRow {
    fn restore(self, scope: WorkScope) -> DomainResult<Attachment> {
        let record = Record::restore(
            self.owner_id,
            self.id,
            Timestamp::from_microsecond(self.created_at).map_err(invalid)?,
            Timestamp::from_microsecond(self.updated_at).map_err(invalid)?,
            self.revision,
            None,
        )
        .map_err(invalid)?;
        let fields = AttachmentFields {
            file_name: self.file_name,
            media_type: self.media_type,
            byte_size: u64::try_from(self.byte_size).map_err(invalid)?,
        };
        Attachment::restore_stored(record, scope.target(), fields, self.file_id).map_err(invalid)
    }
}

fn write_error(error: sqlx::Error) -> DomainError {
    if error
        .as_database_error()
        .is_some_and(|err| err.is_unique_violation())
    {
        DomainError::business_rule("The record ID is already in use.", "DUPLICATE_ID")
    } else {
        DomainError::internal("database.attachments.write.failed", error)
    }
}

fn missing(scope: WorkScope) -> DomainError {
    DomainError::not_found("Work item", scope.item_id.to_string())
}

macro_rules! metadata {
    ($query:expr,$scope:ident,$item:ident) => {
        $query
            .bind($item.id())
            .bind($item.record().owner())
            .bind($scope.parent.project_id())
            .bind($scope.item_id)
            .bind($item.file_name())
            .bind($item.media_type())
            .bind(i64::try_from($item.byte_size()).map_err(invalid)?)
            .bind($item.file_id())
    };
}

/// Only call from a transaction holding the project lock. Existing tombstones stay intact.
pub(crate) trait AttachmentCascade {
    async fn delete_attachments(
        &mut self,
        edit: Edit,
        project_id: Uuid,
        work_id: Option<Uuid>,
    ) -> DomainResult<()>;
}

macro_rules! attachment_repository {
    ($name:ident,$db:ty,$lock:literal) => {
        #[derive(Clone, Debug)]
        pub struct $name {
            pool: Pool<$db>,
            owner_max_bytes: Option<u64>,
        }

        impl $name {
            pub fn new(pool: Pool<$db>) -> Self {
                Self {
                    pool,
                    owner_max_bytes: None,
                }
            }

            pub fn with_owner_max_bytes(mut self, limit: Option<u64>) -> Self {
                self.owner_max_bytes = limit;
                self
            }

            async fn begin(
                &self,
                owner: Uuid,
                scope: WorkScope,
                item: &Attachment,
                previous: Option<Uuid>,
            ) -> DomainResult<Transaction<'static, $db>> {
                if scope.target() != item.target() {
                    return Err(missing(scope));
                }
                let mut tx = self.pool.begin_write(owner).await.map_err(write_error)?;
                if let Some(limit) = self.owner_max_bytes
                    && !item.record().is_deleted()
                {
                    tx.check_quota(owner, limit, item.byte_size(), previous)
                        .await?;
                }
                sqlx::query(concat!(
                    "SELECT id FROM records WHERE owner_id = $1 AND id = $2
                     AND kind = 'project' AND deleted_at IS NULL ",
                    $lock
                ))
                .bind(owner)
                .bind(scope.parent.project_id())
                .fetch_optional(&mut *tx)
                .await
                .map_err(write_error)?
                .ok_or_else(|| missing(scope))?;
                let live = scoped!(sqlx::query_scalar::<_, bool>(TARGET), owner, scope)
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(write_error)?;
                if !live {
                    return Err(missing(scope));
                }
                Ok(tx)
            }
        }

        impl AttachmentCascade for Transaction<'_, $db> {
            async fn delete_attachments(
                &mut self,
                edit: Edit,
                project_id: Uuid,
                work_id: Option<Uuid>,
            ) -> DomainResult<()> {
                let live = sqlx::query_scalar::<_, i64>(sql::LIVE)
                    .bind(edit.owner)
                    .bind(project_id)
                    .bind(work_id)
                    .fetch_one(&mut **self)
                    .await
                    .map_err(write_error)?;
                let deleted = sqlx::query(sql::CASCADE)
                    .bind(edit.owner)
                    .bind(project_id)
                    .bind(work_id)
                    .bind(edit.at.as_microsecond())
                    .execute(&mut **self)
                    .await
                    .map_err(write_error)?;
                if u64::try_from(live).ok() != Some(deleted.rows_affected()) {
                    return Err(stale());
                }
                Ok(())
            }
        }

        #[async_trait]
        impl AttachmentRepository for $name {
            async fn create(
                &self,
                owner: Uuid,
                scope: WorkScope,
                item: &Attachment,
            ) -> DomainResult<()> {
                validate_create(owner, item.record(), "attachment")?;
                let mut tx = self.begin(owner, scope, item, None).await?;
                Self::reserve(&mut tx, item.file_id()).await?;
                sqlx::query(sql::INSERT_RECORD)
                    .bind(item.id())
                    .bind(owner)
                    .bind(item.record().created_at().as_microsecond())
                    .execute(&mut *tx)
                    .await
                    .map_err(write_error)?;
                let kind = match item.target() {
                    AttachmentTarget::Task(_) => "task",
                    AttachmentTarget::Subtask(_) => "subtask",
                };
                metadata!(sqlx::query(sql::INSERT), scope, item)
                    .bind(kind)
                    .execute(&mut *tx)
                    .await
                    .map_err(write_error)?;
                tx.commit().await.map_err(write_error)
            }

            async fn get(
                &self,
                owner: Uuid,
                scope: WorkScope,
                id: Uuid,
            ) -> DomainResult<Option<Attachment>> {
                let row = scoped!(sqlx::query_as::<_, AttachmentRow>(sql::GET), owner, scope)
                    .bind(id)
                    .fetch_optional(&self.pool)
                    .await
                    .map_err(|err| DomainError::internal("database.attachments.get.failed", err))?;
                row.map(|row| row.restore(scope)).transpose()
            }

            async fn list(
                &self,
                owner: Uuid,
                scope: WorkScope,
                page: PaginationOptions,
            ) -> DomainResult<PaginatedResult<Attachment>> {
                let rows = scoped!(sqlx::query_as::<_, AttachmentRow>(sql::LIST), owner, scope)
                    .bind(i64::from(page.limit))
                    .bind(i64::from(page.offset));
                let count = scoped!(sqlx::query_scalar::<_, i64>(sql::COUNT), owner, scope);
                let (rows, total) =
                    tokio::try_join!(rows.fetch_all(&self.pool), count.fetch_optional(&self.pool))
                        .map_err(|err| {
                            DomainError::internal("database.attachments.list.failed", err)
                        })?;
                let total = total.ok_or_else(|| missing(scope))?;
                Ok(PaginatedResult {
                    items: rows
                        .into_iter()
                        .map(|row| row.restore(scope))
                        .collect::<DomainResult<_>>()?,
                    total: u64::try_from(total).map_err(invalid)?,
                })
            }

            async fn save(
                &self,
                scope: WorkScope,
                edit: Edit,
                item: &Attachment,
            ) -> DomainResult<()> {
                let record = item.record();
                validate_save(edit, record, "attachment")?;
                let mut tx = self.begin(edit.owner, scope, item, Some(edit.id)).await?;
                let changed = sqlx::query(sql::UPDATE_RECORD)
                    .bind(edit.at.as_microsecond())
                    .bind(record.deleted_at().map(|at| at.as_microsecond()))
                    .bind(edit.owner)
                    .bind(edit.id)
                    .bind(edit.expected_revision)
                    .bind(record.created_at().as_microsecond())
                    .execute(&mut *tx)
                    .await
                    .map_err(write_error)?;
                if changed.rows_affected() != 1 {
                    return Err(stale());
                }
                let fields = metadata!(sqlx::query(sql::UPDATE), scope, item)
                    .execute(&mut *tx)
                    .await
                    .map_err(write_error)?;
                if fields.rows_affected() != 1 {
                    return Err(stale());
                }
                tx.commit().await.map_err(write_error)
            }
        }
    };
}

attachment_repository!(PgAttachmentRepository, Postgres, "FOR SHARE");
attachment_repository!(SqliteAttachmentRepository, Sqlite, "");

// Dedicated namespace for attachment metadata publication and orphan collection.
pub(crate) const LOCK_CLASS: i32 = i32::from_be_bytes(*b"matt");

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AttachmentState {
    Live { owner: Uuid, size: u64 },
    Deleted { owner: Uuid },
    Missing,
}

impl PgAttachmentRepository {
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

    async fn reserve(tx: &mut Transaction<'_, Postgres>, id: Uuid) -> DomainResult<()> {
        sqlx::query("SELECT pg_advisory_xact_lock($1, hashtext($2::uuid::text))")
            .bind(LOCK_CLASS)
            .bind(id)
            .execute(&mut **tx)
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
        let rows = sqlx::query_as::<_, (Uuid, Option<Uuid>, bool, Option<i64>)>(
            "SELECT files.id, a.owner_id, r.deleted_at IS NOT NULL, a.byte_size
             FROM unnest($1::uuid[]) AS files(id)
             LEFT JOIN attachments a ON a.file_id = files.id
             LEFT JOIN records r ON r.id = a.id AND r.owner_id = a.owner_id AND r.kind = a.kind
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
            .map(|(id, owner, deleted, size)| {
                (
                    id,
                    match (owner, deleted, size) {
                        (Some(owner), false, Some(size)) => AttachmentState::Live {
                            owner,
                            size: size as u64,
                        },
                        (Some(owner), true, _) => AttachmentState::Deleted { owner },
                        _ => AttachmentState::Missing,
                    },
                )
            })
            .collect())
    }
}

impl SqliteAttachmentRepository {
    // BEGIN IMMEDIATE already acquired the single writer.
    async fn reserve(_: &mut Transaction<'_, Sqlite>, _: Uuid) -> DomainResult<()> {
        Ok(())
    }
}
