use jiff::Timestamp;
use milestones_core::domains::taskies::PairedTaskCreate;
use milestones_core::{
    ActivitySource, DomainError, DomainResult, Edit, LinkApp, Record, WorkFields, WorkHeader,
    WorkParent,
};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::repositories::PgWorkRepository;
use crate::repositories::work::{links, write_error};

impl PgWorkRepository {
    /// The caller holds the exclusive owner lock through the work and reference inserts.
    pub(in crate::repositories) async fn apply_peer_create(
        tx: &mut Transaction<'_, Postgres>,
        owner: Uuid,
        input: PairedTaskCreate,
    ) -> DomainResult<()> {
        if input.reference.app() != LinkApp::Taskies {
            return Err(DomainError::validation(
                "Use the selected Taskies reference.",
            ));
        }
        let parent = WorkParent::Project(input.project);
        let project_record = Self::lock_parent(tx, owner, parent).await?.record()?;
        let archived = sqlx::query_scalar::<_, bool>(
            "SELECT archived FROM projects WHERE owner_id = $1 AND id = $2",
        )
        .bind(owner)
        .bind(input.project)
        .fetch_one(&mut **tx)
        .await
        .map_err(write_error)?;
        if archived {
            return Err(DomainError::business_rule(
                "Archived projects do not accept Taskies changes.",
                "TASKIES_PROJECT_ARCHIVED",
            ));
        }

        let occupied =
            sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM records WHERE id = $1)")
                .bind(input.id)
                .fetch_one(&mut **tx)
                .await
                .map_err(write_error)?;
        if occupied {
            return replay_created(tx, owner, &input).await;
        }

        let now =
            Timestamp::from_microsecond(Timestamp::now().as_microsecond()).map_err(|error| {
                DomainError::internal("database.taskies.create.clock.invalid", error)
            })?;
        let at = now.max(project_record.updated_at());
        let record = Record::new(owner, Some(input.id), at)?;
        let item = WorkHeader::new(
            record,
            WorkFields {
                title: input.title.clone(),
                ..Default::default()
            },
        )?;
        if item.fields().title != input.title {
            return Err(DomainError::validation(
                "Enter a title that Milestones can preserve.",
            ));
        }
        let edit = Edit {
            owner,
            actor: owner,
            id: input.project,
            expected_revision: project_record.revision(),
            at,
        };
        let next = parent.advance(project_record, edit)?;
        Self::insert_created(tx, parent, edit, &item, next, Some(ActivitySource::Taskies)).await?;
        sqlx::query(
            "INSERT INTO work_links
             (owner_id, project_id, work_id, kind, position, app, server, remote_id, taskies_sync_at)
             VALUES ($1, $2, $3, 'task', 0, 'taskies', $4, $5, $6)",
        )
        .bind(owner)
        .bind(input.project)
        .bind(input.id)
        .bind(input.reference.server())
        .bind(input.reference.id())
        .bind(at.as_microsecond())
        .execute(&mut **tx)
        .await
        .map_err(links::failed)?;
        Ok(())
    }
}

async fn replay_created(
    tx: &mut Transaction<'_, Postgres>,
    owner: Uuid,
    input: &PairedTaskCreate,
) -> DomainResult<()> {
    let matching = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (
            SELECT 1 FROM records r
            JOIN work_links l ON l.owner_id = r.owner_id AND l.work_id = r.id AND l.kind = r.kind
            WHERE r.id = $1 AND r.owner_id = $2 AND r.kind = 'task' AND r.deleted_at IS NULL
              AND l.project_id = $3 AND l.app = 'taskies' AND l.server = $4 AND l.remote_id = $5
              AND EXISTS (
                  SELECT 1 FROM record_activity a
                  WHERE a.owner_id = r.owner_id AND a.record_id = r.id AND a.kind = r.kind
                    AND a.revision = 1 AND a.source = 'taskies' AND a.links
              )
        )",
    )
    .bind(input.id)
    .bind(owner)
    .bind(input.project)
    .bind(input.reference.server())
    .bind(input.reference.id())
    .fetch_one(&mut **tx)
    .await
    .map_err(links::failed)?;
    if matching {
        return Ok(());
    }
    Err(DomainError::business_rule(
        "This imported task ID already belongs to a different or deleted record.",
        "PAIRED_CREATE_CONFLICT",
    ))
}
