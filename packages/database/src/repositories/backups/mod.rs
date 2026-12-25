mod merge;
mod snapshot;

use milestones_core::{BackupProjects, DomainError, DomainResult};
use sqlx::PgPool;
use std::net::IpAddr;
use uuid::Uuid;

pub use crate::repositories::backups::merge::{PreparedMerge, ReservedMerge};
pub use crate::repositories::backups::snapshot::Snapshot;
use crate::repositories::owner::OwnerWrite;

#[derive(Clone, Copy, Debug, thiserror::Error)]
pub enum BackupFailure {
    #[error("backup.limit.files")]
    Files,
    #[error("backup.limit.records")]
    Records,
    #[error("backup.limit.metadata")]
    Metadata,
    #[error("backup.limit.archive")]
    Archive,
    #[error("backup.restore-validation.failed")]
    Restore,
}

impl BackupFailure {
    pub fn code(self) -> &'static str {
        match self {
            Self::Files => "files",
            Self::Records => "records",
            Self::Metadata => "metadata",
            Self::Archive => "archive",
            Self::Restore => "restore",
        }
    }
}

#[derive(Clone)]
pub struct PgBackupRepository(PgPool);

#[derive(sqlx::FromRow)]
pub struct Backup {
    pub id: Uuid,
    pub state: String,
    pub artifact: Option<Uuid>,
    pub size_bytes: Option<i64>,
    pub date: String,
    pub requested_at: String,
    pub selected_projects: Option<i32>,
    pub include_attachments: bool,
    pub failure_reason: Option<String>,
}

#[derive(sqlx::FromRow)]
pub struct BackupAttempt {
    pub owner_id: Uuid,
    pub id: Uuid,
    pub artifact: Uuid,
    pub project_ids: Option<Vec<Uuid>>,
    pub include_attachments: bool,
}

impl PgBackupRepository {
    pub fn new(pool: PgPool) -> Self {
        Self(pool)
    }

    /// None indicates an active export with different options. Compare and
    /// coalesce under the unique owner index, including concurrent requests.
    pub async fn enqueue(
        &self,
        owner: Uuid,
        peer: Option<IpAddr>,
        projects: Option<&BackupProjects>,
        include_attachments: bool,
    ) -> DomainResult<Option<Backup>> {
        let ids = projects.map(BackupProjects::ids);
        if let Some(ids) = ids {
            let available = sqlx::query_scalar::<_, bool>(
                "SELECT count(*) = cardinality($2::uuid[]) FROM projects
                 JOIN records USING (owner_id, id, kind)
                 WHERE owner_id = $1 AND id = ANY($2) AND deleted_at IS NULL",
            )
            .bind(owner)
            .bind(ids)
            .fetch_one(&self.0)
            .await
            .map_err(|err| DomainError::internal("database.backups.scope.failed", err))?;
            if !available {
                return Err(DomainError::validation("Choose only available projects.")
                    .with_field("projectIds"));
            }
        }
        let id = Uuid::now_v7();
        let failed = |err| DomainError::internal("database.backups.enqueue.failed", err);
        let mut tx = self.0.begin_write(owner).await?;
        let backup = sqlx::query_as::<_, Backup>(
            "INSERT INTO backup_exports (owner_id, id, project_ids, include_attachments) VALUES ($1, $2, $3, $4)
             ON CONFLICT (owner_id) WHERE state <> 'ready' DO UPDATE SET
               id = CASE WHEN backup_exports.state = 'failed' THEN excluded.id ELSE backup_exports.id END,
               attempts = CASE WHEN backup_exports.state = 'failed' THEN 0 ELSE backup_exports.attempts END,
               requested_at = CASE WHEN backup_exports.state = 'failed' THEN now() ELSE backup_exports.requested_at END,
               next_attempt = CASE WHEN backup_exports.state = 'failed' THEN now() ELSE backup_exports.next_attempt END,
               failure_reason = NULL,
               project_ids = excluded.project_ids, include_attachments = excluded.include_attachments,
               state = CASE WHEN backup_exports.state = 'failed' THEN 'queued' ELSE backup_exports.state END
             WHERE backup_exports.state = 'failed' OR (
               backup_exports.project_ids IS NOT DISTINCT FROM excluded.project_ids
               AND backup_exports.include_attachments = excluded.include_attachments)
             RETURNING id, state, artifact, size_bytes, to_char(requested_at AT TIME ZONE 'UTC', 'YYYY-MM-DD') AS date,
                      to_char(requested_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS requested_at,
                      cardinality(project_ids) AS selected_projects, include_attachments, failure_reason",
        )
        .bind(owner)
        .bind(id)
        .bind(ids)
        .bind(include_attachments)
        .fetch_optional(&mut *tx)
        .await
        .map_err(failed)?;
        // An active export retains its ID. Do not append a second acceptance or change its peer.
        if backup.as_ref().is_some_and(|row| row.id == id) {
            sqlx::query(
                "WITH event AS (
                INSERT INTO security_audit (actor_id, peer_address, event_type, outcome)
                VALUES ($1,$2::text::inet,'backup.export.requested','accepted') RETURNING id
            ) UPDATE backup_exports SET request_event=event.id FROM event
              WHERE backup_exports.owner_id=$1 AND backup_exports.id=$3",
            )
            .bind(owner)
            .bind(peer.map(|ip| ip.to_string()))
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(failed)?;
        }
        tx.commit().await.map_err(failed)?;
        Ok(backup)
    }

    pub async fn get(&self, owner: Uuid, id: Uuid) -> DomainResult<Backup> {
        sqlx::query_as(
            "SELECT id, state, artifact, size_bytes, to_char(requested_at AT TIME ZONE 'UTC', 'YYYY-MM-DD') AS date,
                      to_char(requested_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS requested_at,
                      cardinality(project_ids) AS selected_projects, include_attachments, failure_reason
             FROM backup_exports WHERE owner_id = $1 AND id = $2",
        ).bind(owner).bind(id).fetch_optional(&self.0).await
         .map_err(|err| DomainError::internal("database.backups.get.failed", err))?
         .ok_or_else(|| DomainError::not_found("Backup", id.to_string()))
    }

    pub async fn current(&self, owner: Uuid) -> DomainResult<Option<Backup>> {
        self.current_with_scope(owner, None).await
    }

    /// Only disclose archives whose entire selection is available to the connection.
    pub async fn current_for_projects(
        &self,
        owner: Uuid,
        projects: &[Uuid],
    ) -> DomainResult<Option<Backup>> {
        self.current_with_scope(owner, Some(projects)).await
    }

    async fn current_with_scope(
        &self,
        owner: Uuid,
        projects: Option<&[Uuid]>,
    ) -> DomainResult<Option<Backup>> {
        sqlx::query_as(
            "SELECT id, state, artifact, size_bytes, to_char(requested_at AT TIME ZONE 'UTC', 'YYYY-MM-DD') AS date,
                      to_char(requested_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS requested_at,
                      cardinality(project_ids) AS selected_projects, include_attachments, failure_reason
             FROM backup_exports WHERE owner_id = $1 AND state IN ('queued', 'running', 'ready')
               AND ($2::uuid[] IS NULL OR project_ids <@ $2)
             ORDER BY requested_at DESC, id DESC LIMIT 1",
        )
        .bind(owner)
        .bind(projects)
        .fetch_optional(&self.0)
        .await
        .map_err(|err| DomainError::internal("database.backups.current.failed", err))
    }

    /// Called under the scheduler's exclusive export lock. A running row here
    /// belongs to an interrupted worker. A new artifact fences late completions.
    pub async fn claim(&self, artifact: Uuid) -> sqlx::Result<Option<BackupAttempt>> {
        sqlx::query_as(
            "UPDATE backup_exports SET artifact = $1, state = 'running', attempts = attempts + 1
             WHERE id = (SELECT id FROM backup_exports
               WHERE state IN ('queued','running') AND next_attempt <= now()
               ORDER BY next_attempt, id LIMIT 1 FOR UPDATE SKIP LOCKED)
             RETURNING owner_id, id, artifact, project_ids, include_attachments",
        )
        .bind(artifact)
        .fetch_optional(&self.0)
        .await
    }

    pub async fn fail(
        &self,
        attempt: &BackupAttempt,
        reason: Option<BackupFailure>,
    ) -> sqlx::Result<()> {
        sqlx::query(
            "WITH finished AS (UPDATE backup_exports SET artifact = NULL,
               state = CASE WHEN attempts >= 3 OR $4::text IS NOT NULL THEN 'failed' ELSE 'queued' END,
               failure_reason = $4,
               next_attempt = now() + least(attempts, 2) * interval '1 minute'
             WHERE id = $1 AND artifact = $2 AND state = 'running' AND owner_id = $3
             RETURNING owner_id, state, request_event)
             INSERT INTO security_audit (actor_id, peer_address, event_type, outcome)
             SELECT f.owner_id, e.peer_address, 'backup.export', 'failed'
             FROM finished f LEFT JOIN security_audit e ON e.id = f.request_event AND e.actor_id = f.owner_id
             WHERE f.state = 'failed'",
        )
        .bind(attempt.id)
        .bind(attempt.artifact)
        .bind(attempt.owner_id)
        .bind(reason.map(BackupFailure::code))
        .execute(&self.0)
        .await?;
        Ok(())
    }

    pub async fn publish(&self, attempt: &BackupAttempt, size: i64) -> sqlx::Result<bool> {
        let mut tx = self.0.begin().await?;
        sqlx::query(
            "DELETE FROM backup_exports
             WHERE owner_id = $1 AND state = 'ready' AND project_ids IS NOT DISTINCT FROM $2",
        )
        .bind(attempt.owner_id)
        .bind(&attempt.project_ids)
        .execute(&mut *tx)
        .await?;
        let result = sqlx::query(
            "WITH finished AS (UPDATE backup_exports SET state = 'ready', size_bytes = $4
             WHERE owner_id = $1 AND id = $2 AND artifact = $3 AND state = 'running'
             RETURNING owner_id, request_event)
             INSERT INTO security_audit (actor_id, peer_address, event_type, outcome)
             SELECT f.owner_id, e.peer_address, 'backup.export', 'succeeded'
             FROM finished f LEFT JOIN security_audit e ON e.id = f.request_event AND e.actor_id = f.owner_id",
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
