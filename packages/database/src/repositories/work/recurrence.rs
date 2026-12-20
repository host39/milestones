use jiff::Timestamp;
use milestones_core::{
    ActivitySource, AppLink, DomainError, DomainResult, WorkScope,
    domains::taskies::RecurrenceSummary,
};
use sqlx::{Postgres, Transaction, types::Json};
use uuid::Uuid;

use crate::repositories::{
    PgWorkRepository,
    record::stale,
    work::{kind, links::ACTIVITY, sql},
};

fn failed(_: sqlx::Error) -> DomainError {
    DomainError::internal(
        "database.taskies.recurrence.failed",
        "Taskies recurrence storage unavailable",
    )
}

impl PgWorkRepository {
    pub(in crate::repositories) async fn apply_peer_recurrence(
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        scope: WorkScope,
        link: &AppLink,
        summary: RecurrenceSummary,
    ) -> DomainResult<()> {
        let record = Self::link_target(tx, owner, scope, sql::LINK_TARGET).await?;
        let updated = sqlx::query(
            "INSERT INTO taskies_recurrence (owner_id, work_id, kind, server, remote_id, version, summary)
             VALUES ($1, $2, $3, $4, $5, $6, $7)
             ON CONFLICT (owner_id, work_id, server, remote_id) DO UPDATE
             SET version = EXCLUDED.version, summary = EXCLUDED.summary
             WHERE taskies_recurrence.version < EXCLUDED.version",
        )
        .bind(owner)
        .bind(scope.item_id)
        .bind(kind(scope.parent))
        .bind(link.server())
        .bind(link.id())
        .bind(i64::from(summary.version))
        .bind(Json(summary))
        .execute(&mut **tx)
        .await
        .map_err(failed)?;
        if updated.rows_affected() != 0 {
            Self::advance_taskies_projection(tx, owner, scope, link, &record).await?;
        }
        Ok(())
    }

    pub(in crate::repositories) async fn advance_taskies_projection(
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        scope: WorkScope,
        link: &AppLink,
        record: &milestones_core::Record,
    ) -> DomainResult<()> {
        let now = Timestamp::now().max(record.updated_at());
        let at = now.as_microsecond();
        let revised = sqlx::query(sql::ADVANCE)
            .bind(at)
            .bind(owner)
            .bind(scope.item_id)
            .bind(record.revision())
            .execute(&mut **tx)
            .await
            .map_err(failed)?;
        if revised.rows_affected() != 1 {
            return Err(stale());
        }
        sqlx::query(ACTIVITY)
            .bind(owner)
            .bind(scope.item_id)
            .bind(kind(scope.parent))
            .bind(record.revision() + 1)
            .bind(at)
            .bind(ActivitySource::Taskies.as_str())
            .execute(&mut **tx)
            .await
            .map_err(failed)?;
        Self::mark_taskies_change(tx, owner, scope.item_id, link).await
    }
}
