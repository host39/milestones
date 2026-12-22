use milestones_core::{DomainError, DomainResult, Edit, NotificationKind, WorkHeader, WorkParent};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::repositories::activity::activity_error;
use crate::repositories::notifications::Notice;
use crate::repositories::record::{stale, validate_save};
use crate::repositories::work::{PgWorkRepository, WorkRow, kind, sql};

fn failed(error: sqlx::Error) -> DomainError {
    DomainError::internal("database.work.assignees.failed", error)
}

async fn require_access(
    tx: &mut Transaction<'_, Postgres>,
    owner: Uuid,
    project: Uuid,
    assignees: &[Uuid],
) -> DomainResult<()> {
    let known = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(DISTINCT account_id) FROM project_access
         WHERE owner_id = $1 AND project_id = $2 AND account_id = ANY($3)",
    )
    .bind(owner)
    .bind(project)
    .bind(assignees)
    .fetch_one(&mut **tx)
    .await
    .map_err(failed)?;
    if usize::try_from(known).ok() != Some(assignees.len()) {
        return Err(
            DomainError::validation("Assign only people in the project.").with_field("accountIds"),
        );
    }
    Ok(())
}

impl PgWorkRepository {
    pub(super) async fn replace_assignees(
        &self,
        parent: WorkParent,
        edit: Edit,
        assignees: &[Uuid],
    ) -> DomainResult<WorkHeader> {
        let project = parent.project_id();
        let (mut tx, _) = self.begin(edit.owner, parent).await?;
        let row = sqlx::query_as::<_, WorkRow>(Self::GET)
            .bind(edit.owner)
            .bind(project)
            .bind(parent.task_id())
            .bind(edit.id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(failed)?
            .ok_or_else(|| DomainError::not_found("Work item", edit.id.to_string()))?;
        let mut item = WorkHeader::try_from(row)?;
        require_access(&mut tx, edit.owner, project, assignees).await?;
        let added: Vec<Uuid> = assignees
            .iter()
            .copied()
            .filter(|account| !item.assignees().contains(account))
            .collect();
        item.assign(edit, assignees.to_vec())?;
        let record = item.record();
        if record.revision() == edit.expected_revision {
            return Ok(item);
        }
        validate_save(edit, record, "work item")?;
        let saved = sqlx::query(sql::SAVE_RECORD)
            .bind(edit.at.as_microsecond())
            .bind(None::<i64>)
            .bind(edit.owner)
            .bind(edit.id)
            .bind(kind(parent))
            .bind(edit.expected_revision)
            .bind(record.created_at().as_microsecond())
            .execute(&mut *tx)
            .await
            .map_err(failed)?;
        if saved.rows_affected() != 1 {
            return Err(stale());
        }
        sqlx::query(
            "DELETE FROM work_assignees
             WHERE owner_id = $1 AND work_id = $2 AND account_id <> ALL($3)",
        )
        .bind(edit.owner)
        .bind(edit.id)
        .bind(assignees)
        .execute(&mut *tx)
        .await
        .map_err(failed)?;
        sqlx::query(
            "INSERT INTO work_assignees (owner_id, project_id, work_id, kind, account_id)
             SELECT $1, $2, $3, $4, account FROM unnest($5::uuid[]) AS account
             ON CONFLICT DO NOTHING",
        )
        .bind(edit.owner)
        .bind(project)
        .bind(edit.id)
        .bind(kind(parent))
        .bind(assignees)
        .execute(&mut *tx)
        .await
        .map_err(failed)?;
        sqlx::query(sql::ASSIGNED)
            .bind(edit.owner)
            .bind(edit.id)
            .bind(kind(parent))
            .bind(edit.actor)
            .bind(record.revision())
            .bind(edit.at.as_microsecond())
            .execute(&mut *tx)
            .await
            .map_err(activity_error)?;
        Notice {
            actor: edit.actor,
            owner: edit.owner,
            project,
            work: edit.id,
            at: edit.at,
        }
        .tell(&mut tx, NotificationKind::Assigned, &added)
        .await?;
        tx.commit().await.map_err(failed)?;
        Ok(item)
    }
}
