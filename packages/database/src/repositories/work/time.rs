use milestones_core::{
    DomainError, DomainResult, WorkScope,
    domains::taskies::{TimeEntry, TimeImport},
};
use sqlx::{Postgres, Transaction, types::Json};
use uuid::Uuid;

use crate::repositories::{
    PgWorkRepository,
    work::{kind, sql},
};

fn failed(_: sqlx::Error) -> DomainError {
    DomainError::internal(
        "database.taskies.time.failed",
        "Taskies time storage unavailable",
    )
}

#[derive(sqlx::FromRow)]
struct Stored {
    source_owner: Uuid,
    task_created_at: i64,
    generation: i64,
    entries: Json<Vec<TimeEntry>>,
}

impl PgWorkRepository {
    pub(in crate::repositories) async fn apply_peer_time(
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        scope: WorkScope,
        input: TimeImport,
    ) -> DomainResult<()> {
        let record = Self::link_target(tx, owner, scope, sql::LINK_TARGET).await?;
        let reference = &input.reference;
        let active: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM projects p JOIN records r USING(owner_id,id)
              WHERE p.owner_id = $1 AND p.id = $2 AND r.kind = 'project'
                AND r.deleted_at IS NULL AND NOT p.archived)",
        )
        .bind(owner)
        .bind(scope.parent.project_id())
        .fetch_one(&mut **tx)
        .await
        .map_err(failed)?;
        if !active {
            return Err(DomainError::business_rule(
                "The paired project is unavailable.",
                "PAIRED_TIME_UNAVAILABLE",
            ));
        }
        let previous = sqlx::query_as::<_, Stored>(
            "SELECT source_owner, task_created_at, generation, entries FROM taskies_time
             WHERE owner_id = $1 AND work_id = $2 AND server = $3 AND remote_id = $4",
        )
        .bind(owner)
        .bind(scope.item_id)
        .bind(reference.server())
        .bind(reference.id())
        .fetch_optional(&mut **tx)
        .await
        .map_err(failed)?;
        if let Some(existing) = &previous {
            if existing.source_owner != input.source_owner
                || existing.task_created_at != input.task_created_at
            {
                return Err(DomainError::business_rule(
                    "Use the original Taskies task and account, or unlink the task before replacing the source.",
                    "PAIRED_TIME_SOURCE_CHANGED",
                ));
            }
            if input.generation < existing.generation
                || (input.generation == existing.generation && existing.entries.0 != input.entries)
            {
                return Err(DomainError::business_rule(
                    "A different or newer Taskies time snapshot is already saved.",
                    "PAIRED_TIME_CONFLICT",
                ));
            }
            if input.generation == existing.generation {
                return Ok(());
            }
        }
        let changed = previous.as_ref().map_or(!input.entries.is_empty(), |row| {
            row.entries.0 != input.entries
        });
        sqlx::query(
            "INSERT INTO taskies_time (owner_id, work_id, kind, server, remote_id, source_owner,
                task_created_at, generation, entries)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
             ON CONFLICT (owner_id, work_id, server, remote_id) DO UPDATE
             SET generation = EXCLUDED.generation, entries = EXCLUDED.entries",
        )
        .bind(owner)
        .bind(scope.item_id)
        .bind(kind(scope.parent))
        .bind(reference.server())
        .bind(reference.id())
        .bind(input.source_owner)
        .bind(input.task_created_at)
        .bind(input.generation)
        .bind(Json(input.entries))
        .execute(&mut **tx)
        .await
        .map_err(failed)?;
        if changed {
            Self::advance_taskies_projection(tx, owner, scope, reference, &record).await?;
        }
        Ok(())
    }
}
