use milestones_core::Shared;
use milestones_core::{DomainError, DomainResult, Edit, WorkHeader, WorkParent, require_active};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::repositories::activity::activity_error;
use crate::repositories::owner::OwnerWrite;
use crate::repositories::record::{HeaderRow, stale, validate_save};
use crate::repositories::sharing::confirm_audience;
use crate::repositories::work::{PgWorkRepository, WorkRow, sql, write_error};

/// Labels of the first project cannot be on a task of another one.
const DROP_LABELS: &str =
    "UPDATE records SET revision = revision + 1, updated_at = $4, deleted_at = $4
     WHERE owner_id = $1 AND kind = 'label_assignment' AND deleted_at IS NULL
       AND id IN (SELECT a.id FROM label_assignments a
                  JOIN labels l ON l.owner_id = a.owner_id AND l.id = a.label_id
                  JOIN work_items w ON w.owner_id = a.owner_id AND w.id = a.work_id
                  WHERE a.owner_id = $1 AND a.active AND l.project_id = $2
                    AND (w.id = $3 OR w.parent_id = $3))";

const DROP_VALUES: &str =
    "DELETE FROM task_field_values WHERE owner_id = $1 AND project_id = $2 AND task_id = $3";

const DROP_RANKS: &str =
    "DELETE FROM view_task_order WHERE owner_id = $1 AND project_id = $2 AND task_id = $3";

const LIVE_SUBTASKS: &str =
    "SELECT COUNT(*) FROM work_items w JOIN records r USING (owner_id, id, kind)
     WHERE w.owner_id = $1 AND w.parent_id = $2 AND r.deleted_at IS NULL";

const ADVANCE_SUBTASKS: &str = "UPDATE records SET revision = revision + 1, updated_at = $3
     WHERE owner_id = $1 AND kind = 'subtask' AND deleted_at IS NULL
       AND updated_at <= $3 AND revision < 9223372036854775807
       AND id IN (SELECT id FROM work_items WHERE owner_id = $1 AND parent_id = $2)";

const MOVED: &str =
    "INSERT INTO record_activity (owner_id, record_id, kind, user_id, revision, occurred_at, project)
     SELECT r.owner_id, r.id, r.kind, $3, r.revision, $4, TRUE
     FROM work_items w JOIN records r USING (owner_id, id, kind)
     WHERE w.owner_id = $1 AND (w.id = $2 OR w.parent_id = $2) AND r.deleted_at IS NULL";

/// The foreign keys take the subtasks and what hangs on them along.
const MOVE: &str = "UPDATE work_items SET project_id = $3
     WHERE owner_id = $1 AND project_id = $2 AND id = $4 AND kind = 'task'";

const DROP_PEOPLE: &str = "DELETE FROM work_assignees a
     USING work_items w
     WHERE a.owner_id = $1 AND w.owner_id = a.owner_id AND w.id = a.work_id
       AND (w.id = $3 OR w.parent_id = $3)
       AND NOT EXISTS (SELECT FROM project_access pa WHERE pa.owner_id = a.owner_id
         AND pa.project_id = $2 AND pa.account_id = a.account_id)";

const MOVE_NOTIFICATIONS: &str = "UPDATE notifications SET project_id = $2
     WHERE owner_id = $1 AND work_id IN (
       SELECT id FROM work_items WHERE owner_id = $1 AND (id = $3 OR parent_id = $3))";

/// Subtasks from a backup that were deleted before it was made.
const MOVE_DELETED: &str =
    "UPDATE deleted_work_scope SET project_id = $2 WHERE owner_id = $1 AND parent_id = $3";

impl PgWorkRepository {
    async fn active_project(
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        project: Uuid,
    ) -> DomainResult<HeaderRow> {
        let row = Self::lock_parent(tx, owner, WorkParent::Project(project)).await?;
        let archived = sqlx::query_scalar::<_, bool>(
            "SELECT archived FROM projects WHERE owner_id = $1 AND id = $2",
        )
        .bind(owner)
        .bind(project)
        .fetch_one(&mut **tx)
        .await
        .map_err(write_error)?;
        require_active(archived)?;
        Ok(row)
    }

    async fn advance_subtasks(tx: &mut Transaction<'_, Postgres>, edit: Edit) -> DomainResult<()> {
        let live = sqlx::query_scalar::<_, i64>(LIVE_SUBTASKS)
            .bind(edit.owner)
            .bind(edit.id)
            .fetch_one(&mut **tx)
            .await
            .map_err(write_error)?;
        let advanced = sqlx::query(ADVANCE_SUBTASKS)
            .bind(edit.owner)
            .bind(edit.id)
            .bind(edit.at.as_microsecond())
            .execute(&mut **tx)
            .await
            .map_err(write_error)?;
        // A subtask that is newer than the edit makes the whole move stale.
        if u64::try_from(live).ok() != Some(advanced.rows_affected()) {
            return Err(stale());
        }
        Ok(())
    }

    pub(super) async fn move_to_project(
        &self,
        source: Uuid,
        target: Uuid,
        edit: Edit,
        confirm_sharing: bool,
    ) -> DomainResult<WorkHeader> {
        let owner = edit.owner;
        // Alone, because this locks two projects and rewrites keys that other writers read.
        let mut tx = self.pool.begin_exclusive_write(owner).await?;
        let old_project = Self::active_project(&mut tx, owner, source).await?;
        let new_project = Self::active_project(&mut tx, owner, target).await?;
        let row = sqlx::query_as::<_, WorkRow>(Self::GET)
            .bind(owner)
            .bind(source)
            .bind(None::<Uuid>)
            .bind(edit.id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(write_error)?
            .ok_or_else(|| DomainError::not_found("Task", edit.id.to_string()))?;
        let mut item = WorkHeader::try_from(row)?;
        item.relocate(edit)?;
        validate_save(edit, item.record(), "work item")?;
        if !confirm_sharing {
            confirm_audience(&mut tx, owner, source, Shared::Project(target)).await?;
        }
        let saved = sqlx::query(sql::SAVE_RECORD)
            .bind(edit.at.as_microsecond())
            .bind(None::<i64>)
            .bind(owner)
            .bind(edit.id)
            .bind("task")
            .bind(edit.expected_revision)
            .bind(item.record().created_at().as_microsecond())
            .execute(&mut *tx)
            .await
            .map_err(write_error)?;
        if saved.rows_affected() != 1 {
            return Err(stale());
        }
        Self::advance_subtasks(&mut tx, edit).await?;
        sqlx::query(MOVED)
            .bind(owner)
            .bind(edit.id)
            .bind(edit.actor)
            .bind(edit.at.as_microsecond())
            .execute(&mut *tx)
            .await
            .map_err(activity_error)?;
        sqlx::query(DROP_LABELS)
            .bind(owner)
            .bind(source)
            .bind(edit.id)
            .bind(edit.at.as_microsecond())
            .execute(&mut *tx)
            .await
            .map_err(write_error)?;
        for statement in [DROP_VALUES, DROP_RANKS] {
            sqlx::query(statement)
                .bind(owner)
                .bind(source)
                .bind(edit.id)
                .execute(&mut *tx)
                .await
                .map_err(write_error)?;
        }
        sqlx::query(MOVE)
            .bind(owner)
            .bind(source)
            .bind(target)
            .bind(edit.id)
            .execute(&mut *tx)
            .await
            .map_err(write_error)?;
        for statement in [DROP_PEOPLE, MOVE_NOTIFICATIONS, MOVE_DELETED] {
            sqlx::query(statement)
                .bind(owner)
                .bind(target)
                .bind(edit.id)
                .execute(&mut *tx)
                .await
                .map_err(write_error)?;
        }
        for (project, row) in [(source, old_project), (target, new_project)] {
            let parent = WorkParent::Project(project);
            let next = parent.advance(row.record()?, edit)?;
            Self::advance(&mut tx, parent, next, edit.actor, None).await?;
        }
        let moved = sqlx::query_as::<_, WorkRow>(Self::GET)
            .bind(owner)
            .bind(target)
            .bind(None::<Uuid>)
            .bind(edit.id)
            .fetch_one(&mut *tx)
            .await
            .map_err(write_error)?;
        tx.commit().await.map_err(write_error)?;
        WorkHeader::try_from(moved)
    }
}
