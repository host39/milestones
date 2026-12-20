use milestones_core::{
    AssignmentScope, DomainError, DomainResult, PaginatedResult, PaginationOptions, TaskAssignment,
    WorkParent,
};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::repositories::work::PgWorkRepository;

fn failed(error: sqlx::Error) -> DomainError {
    DomainError::internal("database.task.assignee.failed", error)
}

async fn require_member(
    tx: &mut Transaction<'_, Postgres>,
    scope: AssignmentScope,
    assignee: Uuid,
) -> DomainResult<()> {
    sqlx::query_scalar::<_, Uuid>(
        "SELECT reader_id FROM project_readers
         WHERE owner_id = $1 AND project_id = $2 AND reader_id = $3 AND read_tasks",
    )
    .bind(scope.owner)
    .bind(scope.project)
    .bind(assignee)
    .fetch_optional(&mut **tx)
    .await
    .map_err(failed)?
    .ok_or_else(|| DomainError::not_found("Assignee", assignee.to_string()))?;
    Ok(())
}

impl PgWorkRepository {
    pub(super) async fn assignment_page(
        &self,
        scope: AssignmentScope,
        page: PaginationOptions,
    ) -> DomainResult<TaskAssignment> {
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await
            .map_err(failed)?;
        Self::require_live_top_level_task(&mut tx, scope.owner, scope.project, scope.task, true)
            .await?;
        let assignee = sqlx::query_scalar::<_, Uuid>(
            "SELECT a.assignee_id FROM task_assignees a
             JOIN project_readers g ON g.owner_id = a.owner_id AND g.project_id = a.project_id
               AND g.reader_id = a.assignee_id AND g.read_tasks
             WHERE a.owner_id = $1 AND a.project_id = $2 AND a.task_id = $3",
        )
        .bind(scope.owner)
        .bind(scope.project)
        .bind(scope.task)
        .fetch_optional(&mut *tx)
        .await
        .map_err(failed)?;
        let total = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM project_readers WHERE owner_id = $1 AND project_id = $2 AND read_tasks",
        )
        .bind(scope.owner).bind(scope.project).fetch_one(&mut *tx).await.map_err(failed)?;
        let items = sqlx::query_scalar::<_, Uuid>(
            "SELECT reader_id FROM project_readers WHERE owner_id = $1 AND project_id = $2 AND read_tasks
             ORDER BY reader_id LIMIT $3 OFFSET $4",
        )
        .bind(scope.owner).bind(scope.project).bind(i64::from(page.limit)).bind(i64::from(page.offset))
        .fetch_all(&mut *tx).await.map_err(failed)?;
        tx.commit().await.map_err(failed)?;
        Ok(TaskAssignment {
            assignee,
            candidates: PaginatedResult {
                items,
                total: u64::try_from(total).map_err(|error| {
                    DomainError::internal("database.task.assignee.count", error)
                })?,
            },
        })
    }

    pub(super) async fn check_assignee(
        &self,
        scope: AssignmentScope,
        assignee: Uuid,
    ) -> DomainResult<()> {
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await
            .map_err(failed)?;
        Self::require_live_top_level_task(&mut tx, scope.owner, scope.project, scope.task, false)
            .await?;
        require_member(&mut tx, scope, assignee).await?;
        tx.commit().await.map_err(failed)
    }

    pub(super) async fn update_assignee(
        &self,
        scope: AssignmentScope,
        assignee: Option<Uuid>,
    ) -> DomainResult<()> {
        // Hold the same project record lock as archiving and revoking a grant.
        let (mut tx, _) = self
            .begin(scope.owner, WorkParent::Project(scope.project))
            .await?;
        Self::require_live_top_level_task(&mut tx, scope.owner, scope.project, scope.task, false)
            .await?;
        let result = if let Some(assignee) = assignee {
            require_member(&mut tx, scope, assignee).await?;
            sqlx::query(
                "INSERT INTO task_assignees (owner_id, project_id, task_id, assignee_id) VALUES ($1, $2, $3, $4)
                 ON CONFLICT (owner_id, project_id, task_id) DO UPDATE SET assignee_id = EXCLUDED.assignee_id
                 WHERE task_assignees.assignee_id IS DISTINCT FROM EXCLUDED.assignee_id",
            )
            .bind(scope.owner).bind(scope.project).bind(scope.task).bind(assignee)
            .execute(&mut *tx).await
        } else {
            sqlx::query(
                "DELETE FROM task_assignees WHERE owner_id = $1 AND project_id = $2 AND task_id = $3",
            )
            .bind(scope.owner).bind(scope.project).bind(scope.task)
            .execute(&mut *tx).await
        }.map_err(failed)?;
        if result.rows_affected() != 0 {
            Self::advance_owner_cursor(&mut tx, scope.owner).await?;
        }
        tx.commit().await.map_err(failed)
    }
}
