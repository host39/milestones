use jiff::Timestamp;
use milestones_core::{
    DomainError, DomainResult, LinkApp,
    domains::taskies::{Accepted, Fields, PairedLabel, cursor},
    validate_label_links,
};
use uuid::Uuid;

use crate::repositories::{
    labels::{row::encode_label_links, sql},
    owner::OwnerWrite,
    taskies::{PgTaskiesPull, Row, read_rows},
};

fn failed(_: sqlx::Error) -> DomainError {
    DomainError::internal(
        "database.taskies.label.failed",
        "Taskies label links unavailable",
    )
}

fn unavailable() -> DomainError {
    DomainError::business_rule(
        "The reciprocal Taskies task or selected label changed.",
        "PAIRED_LABEL_UNAVAILABLE",
    )
}

impl PgTaskiesPull {
    pub(super) async fn write_paired_label(
        &self,
        owner: Uuid,
        edit: PairedLabel,
    ) -> DomainResult<Accepted> {
        if cursor(edit.base)? == 0
            || cursor(edit.task_base)? == 0
            || edit.label_reference.app() != LinkApp::Taskies
            || edit.task_reference.app() != LinkApp::Taskies
            || edit.label_reference.server() != edit.task_reference.server()
        {
            return Err(DomainError::validation(
                "Use the existing label and linked task at their current revisions.",
            ));
        }
        let mut tx = self
            .pool
            .begin_exclusive_write(owner)
            .await
            .map_err(failed)?;
        let rows = read_rows(&mut *tx, owner, 0, 2, &[], &[edit.label, edit.task], None)
            .await?
            .into_iter()
            .map(Row::record)
            .collect::<DomainResult<Vec<_>>>()?;
        let task = rows
            .iter()
            .find(|row| row.id == edit.task && row.sequence == edit.task_base)
            .and_then(|row| row.fields.as_ref())
            .ok_or_else(unavailable)?;
        let Fields::Task {
            project,
            parent,
            labels,
            links,
            ..
        } = task
        else {
            return Err(unavailable());
        };
        if !links.as_slice().contains(&edit.task_reference)
            || links
                .as_slice()
                .iter()
                .any(|link| link.app() == LinkApp::Habits)
        {
            return Err(unavailable());
        }
        let project = *project;
        let kind = if parent.is_some() { "subtask" } else { "task" };
        let assigned = labels.contains(&edit.label);
        let active: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM projects p JOIN records r USING(owner_id,id,kind)
              WHERE p.owner_id = $1 AND p.id = $2 AND r.deleted_at IS NULL AND NOT p.archived)",
        )
        .bind(owner)
        .bind(project)
        .fetch_one(&mut *tx)
        .await
        .map_err(failed)?;
        if !active {
            return Err(unavailable());
        }

        let label = rows
            .into_iter()
            .find(|row| row.id == edit.label && row.sequence == edit.base)
            .ok_or_else(unavailable)?;
        let Some(Fields::Label {
            project: label_project,
            mut links,
            ..
        }) = label.fields
        else {
            return Err(unavailable());
        };
        if label_project.is_some_and(|id| id != project) {
            return Err(unavailable());
        }
        let present = links.as_slice().contains(&edit.label_reference);
        if let Some(selected_project) = edit.assign_project {
            if selected_project != project || !edit.linked || !present {
                return Err(unavailable());
            }
            let sequence = if assigned {
                edit.task_base
            } else {
                let id = Uuid::now_v7();
                sqlx::query(sql::INSERT_RECORD)
                    .bind(id)
                    .bind(owner)
                    .bind("label_assignment")
                    .bind(Timestamp::now().as_microsecond())
                    .execute(&mut *tx)
                    .await
                    .map_err(failed)?;
                let inserted = sqlx::query(sql::ASSIGN)
                    .bind(id)
                    .bind(owner)
                    .bind(edit.label)
                    .bind(project)
                    .bind(edit.task)
                    .bind(kind)
                    .execute(&mut *tx)
                    .await
                    .map_err(failed)?;
                if inserted.rows_affected() != 1 {
                    return Err(unavailable());
                }
                sqlx::query("SET CONSTRAINTS advance_owner_cursor IMMEDIATE")
                    .execute(&mut *tx)
                    .await
                    .map_err(failed)?;
                sqlx::query_scalar("SELECT seq FROM record_changes WHERE owner_id = $1 AND id = $2")
                    .bind(owner)
                    .bind(id)
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(failed)?
            };
            tx.commit().await.map_err(failed)?;
            return Ok(Accepted {
                id: edit.task,
                sequence: cursor(sequence)?,
            });
        }
        let mut sequence = label.sequence;
        if present != edit.linked {
            if edit.linked {
                links.insert(edit.label_reference)?;
            } else {
                links.unlink(&edit.label_reference);
            }
            validate_label_links(&links)?;
            sqlx::query("UPDATE labels SET label_links = $3 WHERE owner_id = $1 AND id = $2")
                .bind(owner)
                .bind(edit.label)
                .bind(encode_label_links(&links))
                .execute(&mut *tx)
                .await
                .map_err(failed)?;
            sqlx::query(
                "UPDATE records SET revision = revision + 1, updated_at = GREATEST(updated_at, $3)
                 WHERE owner_id = $1 AND id = $2 AND kind = 'label' AND deleted_at IS NULL",
            )
            .bind(owner)
            .bind(edit.label)
            .bind(Timestamp::now().as_microsecond())
            .execute(&mut *tx)
            .await
            .map_err(failed)?;
            sqlx::query("SET CONSTRAINTS advance_owner_cursor IMMEDIATE")
                .execute(&mut *tx)
                .await
                .map_err(failed)?;
            sequence = sqlx::query_scalar(
                "SELECT seq FROM record_changes WHERE owner_id = $1 AND id = $2",
            )
            .bind(owner)
            .bind(edit.label)
            .fetch_one(&mut *tx)
            .await
            .map_err(failed)?;
        }
        tx.commit().await.map_err(failed)?;
        Ok(Accepted {
            id: edit.label,
            sequence: cursor(sequence)?,
        })
    }
}
