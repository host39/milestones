//! Preview and replacement bind the archive to the same owner's planning revision.
use milestones_core::DomainResult;
use sqlx::{Executor, Postgres};
use uuid::Uuid;

use crate::repositories::PgBackupRepository;
use crate::repositories::backups::merge::{Tx, failed};

async fn revision<'a>(
    db: impl Executor<'a, Database = Postgres>,
    owner: Uuid,
) -> sqlx::Result<i64> {
    Ok(
        sqlx::query_scalar("SELECT revision FROM owner_changes WHERE owner_id=$1")
            .bind(owner)
            .fetch_optional(db)
            .await?
            .unwrap_or(0),
    )
}

impl PgBackupRepository {
    /// Unlike the live updates cursor, this excludes invitations and other owners' data.
    pub async fn replacement_revision(&self, owner: Uuid) -> DomainResult<i64> {
        revision(&self.0, owner).await.map_err(failed)
    }
}

/// Called inside the exclusive owner transaction, after archive validation.
pub(super) async fn clear(
    tx: &mut Tx,
    owner: Uuid,
    expected: i64,
    incoming: &[Uuid],
) -> sqlx::Result<bool> {
    if revision(&mut **tx, owner).await? != expected {
        return Ok(false);
    }
    // Even replacing an empty workspace must consume the preview.
    sqlx::query(
        "INSERT INTO owner_changes(owner_id,revision) VALUES ($1,1)
        ON CONFLICT(owner_id) DO UPDATE SET revision=owner_changes.revision+1",
    )
    .bind(owner)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "INSERT INTO retired_attachments (owner_id,file_id)
        SELECT owner_id,file_id FROM attachments WHERE owner_id=$1",
    )
    .bind(owner)
    .execute(&mut **tx)
    .await?;
    sqlx::query("SELECT set_config('milestones.replace_owner',$1::uuid::text,true)")
        .bind(owner)
        .execute(&mut **tx)
        .await?;
    // Memberships reference retained records, including tombstones from earlier
    // versions. Never reuse their grants or invitations for restored content.
    for statement in [
        "DELETE FROM members WHERE owner_id=$1",
        "DELETE FROM record_activity WHERE owner_id=$1",
        "DELETE FROM search_documents WHERE owner_id=$1",
        "DELETE FROM deleted_work_scope WHERE owner_id=$1",
        "DELETE FROM status_updates WHERE owner_id=$1",
        "DELETE FROM dependencies WHERE owner_id=$1",
        "DELETE FROM label_assignments WHERE owner_id=$1",
        "DELETE FROM labels WHERE owner_id=$1",
        "DELETE FROM attachments WHERE owner_id=$1",
        "DELETE FROM view_task_order WHERE owner_id=$1",
        "DELETE FROM task_field_values WHERE owner_id=$1",
        "DELETE FROM work_links WHERE owner_id=$1",
        "DELETE FROM taskies_recurrence WHERE owner_id=$1",
        "DELETE FROM work_items WHERE owner_id=$1",
        "DELETE FROM board_wip_limits WHERE owner_id=$1",
        "DELETE FROM view_visible_fields WHERE owner_id=$1",
        "DELETE FROM project_views WHERE owner_id=$1",
        "DELETE FROM project_field_options WHERE owner_id=$1",
        "DELETE FROM project_field_iterations WHERE owner_id=$1",
        "DELETE FROM project_fields WHERE owner_id=$1",
        "DELETE FROM projects WHERE owner_id=$1",
        "DELETE FROM goals WHERE owner_id=$1",
    ] {
        sqlx::query(statement)
            .bind(owner)
            .execute(&mut **tx)
            .await?;
    }
    // Never release a global identity. Keep a content-free deletion marker
    // for sync clients, separate from the archive's own activity tombstones.
    sqlx::query(
        "UPDATE records SET retired=true, revision=revision+1,
        updated_at=greatest(updated_at, (extract(epoch FROM now())*1000000)::bigint),
        deleted_at=greatest(updated_at, (extract(epoch FROM now())*1000000)::bigint)
        WHERE owner_id=$1 AND NOT retired AND id <> ALL($2)",
    )
    .bind(owner)
    .bind(incoming)
    .execute(&mut **tx)
    .await?;
    Ok(true)
}
