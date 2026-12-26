//! Installation-wide security records. Only the administrator router exposes this reader.
use milestones_core::domains::sealed::BackupAudit;
use milestones_core::{DomainError, DomainResult, PaginatedResult, PaginationOptions};
use sqlx::{PgExecutor, PgPool};
use uuid::Uuid;

#[derive(Clone)]
pub struct PgAuditRepository(PgPool);

#[derive(sqlx::FromRow)]
pub struct AuditEntry {
    pub occurred_at: String,
    pub actor_id: Uuid,
    pub event_type: String,
    pub outcome: String,
    pub peer_address: Option<String>,
}

impl PgAuditRepository {
    pub fn new(pool: PgPool) -> Self {
        Self(pool)
    }

    pub async fn failed_restore(&self, actor: Uuid, audit: BackupAudit) {
        // Preserve the restore rejection if the audit sink is also unavailable.
        if restore(&self.0, actor, audit, "failed").await.is_err() {
            tracing::warn!("database.audit.restore-failure.failed");
        }
    }

    pub async fn list(
        &self,
        event_type: Option<&str>,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<AuditEntry>> {
        let failed = |err| DomainError::internal("database.audit.list.failed", err);
        let mut tx = self
            .0
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await
            .map_err(failed)?;
        let total = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM security_audit WHERE $1::text IS NULL OR event_type=$1",
        )
        .bind(event_type)
        .fetch_one(&mut *tx)
        .await
        .map_err(failed)?;
        let items = sqlx::query_as::<_, AuditEntry>(
            r#"SELECT
                to_char(occurred_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"') AS occurred_at,
                actor_id, event_type, outcome, host(peer_address) AS peer_address
            FROM security_audit WHERE $1::text IS NULL OR event_type=$1
            ORDER BY security_audit.occurred_at DESC, id DESC LIMIT $2 OFFSET $3"#,
        )
            .bind(event_type).bind(i64::from(page.limit)).bind(i64::from(page.offset))
            .fetch_all(&mut *tx).await.map_err(failed)?;
        tx.commit().await.map_err(failed)?;
        Ok(PaginatedResult {
            items,
            total: u64::try_from(total)
                .map_err(|err| DomainError::internal("database.audit.count.invalid", err))?,
        })
    }

    /// Bound each run so retention cannot monopolize the installation's write load.
    pub async fn purge(&self, days: u16) -> sqlx::Result<u64> {
        if !(1..=3650).contains(&days) {
            return Err(sqlx::Error::Protocol(
                "Invalid security audit retention period".into(),
            ));
        }
        let mut tx = self.0.begin().await?;
        sqlx::query("SELECT set_config('milestones.audit_retention_days', $1, true)")
            .bind(days.to_string())
            .execute(&mut *tx)
            .await?;
        let result = sqlx::query(
            "DELETE FROM security_audit WHERE id IN (
                 SELECT id FROM security_audit
                 WHERE occurred_at < now() - $1::integer * interval '24 hours'
                 ORDER BY occurred_at,id LIMIT 10000
            )",
        )
        .bind(i32::from(days))
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(result.rows_affected())
    }
}

/// Success is written through the caller's transaction so it commits with the imported data.
pub(crate) async fn restore<'a>(
    executor: impl PgExecutor<'a>,
    actor: Uuid,
    audit: BackupAudit,
    outcome: &'static str,
) -> DomainResult<()> {
    sqlx::query(
        "INSERT INTO security_audit (actor_id,peer_address,event_type,outcome)
         VALUES ($1,$2::text::inet,'backup.restore',$3)",
    )
    .bind(actor)
    .bind(audit.peer.map(|ip| ip.to_string()))
    .bind(outcome)
    .execute(executor)
    .await
    .map_err(|error| DomainError::internal("database.audit.restore.failed", error))?;
    Ok(())
}
