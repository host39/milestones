use milestones_core::{
    AppLink, DomainError, DomainResult, LinkApp, WorkParent, WorkScope,
    domains::taskies::{Accepted, Fields, TimeEntry, TimeImport, cursor},
};
use sqlx::types::Json;
use uuid::Uuid;

use crate::repositories::taskies::{PgTaskiesPull, Row, read_rows};
use crate::repositories::{PgWorkRepository, owner::OwnerWrite};

fn failed(_: sqlx::Error) -> DomainError {
    DomainError::internal(
        "database.taskies.time.failed",
        "Taskies time storage unavailable",
    )
}

macro_rules! active {
    () => {
        " FROM taskies_time s
          JOIN records r ON r.owner_id = s.owner_id AND r.id = s.work_id AND r.kind = s.kind
          JOIN work_links l ON l.owner_id = s.owner_id AND l.work_id = s.work_id
             AND l.app = 'taskies' AND l.server = s.server AND l.remote_id = s.remote_id
          WHERE s.owner_id = $1 AND s.work_id = $2 AND r.deleted_at IS NULL"
    };
}

impl PgTaskiesPull {
    pub(super) async fn read_time_links(
        &self,
        owner: Uuid,
        task: Uuid,
    ) -> DomainResult<Vec<(String, String, i32)>> {
        sqlx::query_as(concat!(
            "SELECT s.server, s.remote_id, jsonb_array_length(s.entries)",
            active!(),
            " ORDER BY l.position",
        ))
        .bind(owner)
        .bind(task)
        .fetch_all(&self.pool)
        .await
        .map_err(failed)
    }

    pub(super) async fn read_time_entries(
        &self,
        owner: Uuid,
        task: Uuid,
        reference: &AppLink,
    ) -> DomainResult<Vec<TimeEntry>> {
        let row: Json<Vec<TimeEntry>> = sqlx::query_scalar(concat!(
            "SELECT s.entries",
            active!(),
            " AND s.server = $3 AND s.remote_id = $4",
        ))
        .bind(owner)
        .bind(task)
        .bind(reference.server())
        .bind(reference.id())
        .fetch_optional(&self.pool)
        .await
        .map_err(failed)?
        .ok_or_else(|| DomainError::not_found("Taskies time", task.to_string()))?;
        Ok(row.0)
    }

    pub(super) async fn write_time_entries(
        &self,
        owner: Uuid,
        mut input: TimeImport,
    ) -> DomainResult<Accepted> {
        input.validate()?;
        let task = input.task;
        let mut tx = self
            .pool
            .begin_exclusive_write(owner)
            .await
            .map_err(failed)?;
        let current = read_rows(&mut *tx, owner, 0, 1, &[], &[task], None)
            .await?
            .into_iter()
            .next()
            .map(Row::record)
            .transpose()?
            .ok_or_else(|| DomainError::not_found("Task", task.to_string()))?;
        let Some(Fields::Task {
            project,
            parent,
            links,
            ..
        }) = current.fields
        else {
            return Err(DomainError::not_found("Task", task.to_string()));
        };
        if current.sequence != input.base {
            return Err(DomainError::business_rule(
                "The Milestones task changed while reading Taskies time.",
                "PAIRED_TIME_CONFLICT",
            ));
        }
        if input.reference.app() != LinkApp::Taskies
            || !links.as_slice().contains(&input.reference)
            || links
                .as_slice()
                .iter()
                .any(|link| link.app() == LinkApp::Habits)
        {
            return Err(DomainError::business_rule(
                "Both selected task links are required.",
                "PAIRED_TIME_UNAVAILABLE",
            ));
        }
        let parent = parent.map_or(WorkParent::Project(project), |task_id| WorkParent::Task {
            project_id: project,
            task_id,
        });
        PgWorkRepository::apply_peer_time(
            &mut tx,
            owner,
            WorkScope {
                parent,
                item_id: task,
            },
            input,
        )
        .await?;
        sqlx::query("SET CONSTRAINTS advance_owner_cursor IMMEDIATE")
            .execute(&mut *tx)
            .await
            .map_err(failed)?;
        let sequence: i64 =
            sqlx::query_scalar("SELECT seq FROM record_changes WHERE owner_id = $1 AND id = $2")
                .bind(owner)
                .bind(task)
                .fetch_one(&mut *tx)
                .await
                .map_err(failed)?;
        tx.commit().await.map_err(failed)?;
        Ok(Accepted {
            id: task,
            sequence: cursor(sequence)?,
        })
    }
}
