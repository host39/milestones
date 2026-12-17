mod snapshot;

use milestones_core::{DomainError, DomainResult};
use sqlx::PgPool;
use uuid::Uuid;

pub use crate::repositories::backups::snapshot::Snapshot;

#[derive(Clone)]
pub struct PgBackupRepository(PgPool);

#[derive(sqlx::FromRow)]
pub struct Backup {
    pub id: Uuid,
    pub state: String,
    pub artifact: Option<Uuid>,
    pub size_bytes: Option<i64>,
    pub date: String,
}

#[derive(sqlx::FromRow)]
pub struct BackupAttempt {
    pub owner_id: Uuid,
    pub id: Uuid,
    pub artifact: Uuid,
}

impl PgBackupRepository {
    pub fn new(pool: PgPool) -> Self {
        Self(pool)
    }

    pub async fn enqueue(&self, owner: Uuid, id: Uuid) -> DomainResult<Backup> {
        sqlx::query_as(
            "INSERT INTO backup_exports (owner_id, id) VALUES ($1, $2)
             ON CONFLICT (owner_id) WHERE state <> 'ready' DO UPDATE SET
               id = CASE WHEN backup_exports.state = 'failed' THEN excluded.id ELSE backup_exports.id END,
               attempts = CASE WHEN backup_exports.state = 'failed' THEN 0 ELSE backup_exports.attempts END,
               requested_at = CASE WHEN backup_exports.state = 'failed' THEN now() ELSE backup_exports.requested_at END,
               next_attempt = CASE WHEN backup_exports.state = 'failed' THEN now() ELSE backup_exports.next_attempt END,
               state = CASE WHEN backup_exports.state = 'failed' THEN 'queued' ELSE backup_exports.state END
             RETURNING id, state, artifact, size_bytes, to_char(requested_at AT TIME ZONE 'UTC', 'YYYY-MM-DD') AS date",
        ).bind(owner).bind(id).fetch_one(&self.0).await
         .map_err(|err| DomainError::internal("database.backups.enqueue.failed", err))
    }

    pub async fn get(&self, owner: Uuid, id: Uuid) -> DomainResult<Backup> {
        sqlx::query_as(
            "SELECT id, state, artifact, size_bytes, to_char(requested_at AT TIME ZONE 'UTC', 'YYYY-MM-DD') AS date
             FROM backup_exports WHERE owner_id = $1 AND id = $2",
        ).bind(owner).bind(id).fetch_optional(&self.0).await
         .map_err(|err| DomainError::internal("database.backups.get.failed", err))?
         .ok_or_else(|| DomainError::not_found("Backup", id.to_string()))
    }

    /// Called under the scheduler's exclusive export lock. A running row here
    /// belongs to an interrupted worker. A new artifact fences late completions.
    pub async fn claim(&self, artifact: Uuid) -> sqlx::Result<Option<BackupAttempt>> {
        sqlx::query_as(
            "UPDATE backup_exports SET artifact = $1, state = 'running', attempts = attempts + 1
             WHERE id = (SELECT id FROM backup_exports
               WHERE state IN ('queued','running') AND next_attempt <= now()
               ORDER BY next_attempt, id LIMIT 1 FOR UPDATE SKIP LOCKED)
             RETURNING owner_id, id, artifact",
        )
        .bind(artifact)
        .fetch_optional(&self.0)
        .await
    }

    pub async fn fail(&self, attempt: &BackupAttempt) -> sqlx::Result<()> {
        sqlx::query(
            "UPDATE backup_exports SET artifact = NULL,
               state = CASE WHEN attempts >= 3 THEN 'failed' ELSE 'queued' END,
               next_attempt = now() + least(attempts, 2) * interval '1 minute'
             WHERE id = $1 AND artifact = $2 AND state = 'running'",
        )
        .bind(attempt.id)
        .bind(attempt.artifact)
        .execute(&self.0)
        .await?;
        Ok(())
    }

    pub async fn publish(&self, attempt: &BackupAttempt, size: i64) -> sqlx::Result<bool> {
        let mut tx = self.0.begin().await?;
        sqlx::query("DELETE FROM backup_exports WHERE owner_id = $1 AND state = 'ready'")
            .bind(attempt.owner_id)
            .execute(&mut *tx)
            .await?;
        let result = sqlx::query(
            "UPDATE backup_exports SET state = 'ready', size_bytes = $4
             WHERE owner_id = $1 AND id = $2 AND artifact = $3 AND state = 'running'",
        )
        .bind(attempt.owner_id)
        .bind(attempt.id)
        .bind(attempt.artifact)
        .bind(size)
        .execute(&mut *tx)
        .await?;
        if result.rows_affected() == 0 {
            tx.rollback().await?;
            return Ok(false);
        }
        tx.commit().await?;
        Ok(true)
    }

    pub async fn retired(&self) -> sqlx::Result<Vec<Uuid>> {
        sqlx::query_scalar(
            "SELECT artifact FROM retired_archives WHERE next_attempt <= now()
             ORDER BY next_attempt, artifact LIMIT 32",
        )
        .fetch_all(&self.0)
        .await
    }

    pub async fn defer_retirement(&self, artifact: Uuid) -> sqlx::Result<()> {
        sqlx::query(
            "UPDATE retired_archives SET next_attempt = now() + retry_seconds * interval '1 second',
               retry_seconds = least(retry_seconds * 2, 3600) WHERE artifact = $1",
        )
        .bind(artifact)
        .execute(&self.0)
        .await?;
        Ok(())
    }

    pub async fn forget(&self, artifact: Uuid) -> sqlx::Result<()> {
        sqlx::query("DELETE FROM retired_archives WHERE artifact = $1")
            .bind(artifact)
            .execute(&self.0)
            .await?;
        Ok(())
    }
}
