use jiff::Timestamp;
use milestones_core::domains::mcp::guard_creation_undo;
use milestones_core::{DomainError, DomainResult, Edit};
use sqlx::{Postgres, Transaction};

// The caller holds the exclusive owner lock through the check and cascade. The timestamps allow
// the view created with a project and the content created by a project copy to be removed with it.
const BLOCKERS: &str = "WITH work AS MATERIALIZED (
    SELECT w.id, w.kind, r.updated_at
    FROM work_items w JOIN records r USING (owner_id, id, kind)
    WHERE w.owner_id = $1 AND r.deleted_at IS NULL AND (
        ($3 = 'project' AND w.project_id = $2)
        OR ($3 IN ('task', 'subtask') AND (w.id = $2 OR w.parent_id = $2))
    )
), members_here AS (
    SELECT accepted_at FROM members WHERE owner_id = $1 AND record_id = $2
)
SELECT array_remove(ARRAY[
    CASE WHEN $3 = 'goal' AND EXISTS (
        SELECT FROM projects p JOIN records r USING (owner_id, id, kind)
        WHERE p.owner_id = $1 AND p.goal_id = $2 AND r.deleted_at IS NULL
    ) THEN 'linked projects' END,
    CASE WHEN EXISTS (
        SELECT FROM status_updates WHERE owner_id = $1 AND record_id = $2
    ) THEN 'status updates' END,
    CASE WHEN EXISTS (SELECT FROM members_here WHERE accepted_at IS NOT NULL) THEN 'members' END,
    CASE WHEN EXISTS (SELECT FROM members_here WHERE accepted_at IS NULL) THEN 'invitations' END,
    CASE WHEN EXISTS (
        SELECT FROM attachments a JOIN records r USING (owner_id, id, kind)
        WHERE a.owner_id = $1 AND r.deleted_at IS NULL
          AND (a.goal_id = $2 OR a.work_id IN (SELECT id FROM work))
    ) THEN 'files' END,
    CASE WHEN EXISTS (
        SELECT FROM task_comments WHERE owner_id = $1 AND task_id IN (SELECT id FROM work)
    ) THEN 'comments' END,
    CASE WHEN EXISTS (
        SELECT FROM label_assignments a JOIN records r USING (owner_id, id, kind)
        WHERE a.owner_id = $1 AND a.active AND r.deleted_at IS NULL AND r.updated_at > $4
          AND a.work_id IN (SELECT id FROM work)
    ) THEN 'label assignments' END,
    CASE WHEN $3 = 'project' AND EXISTS (
        SELECT FROM work WHERE updated_at > $4
    ) THEN 'tasks or subtasks' END,
    CASE WHEN $3 = 'task' AND EXISTS (
        SELECT FROM work WHERE kind = 'subtask'
    ) THEN 'subtasks' END,
    CASE WHEN $3 = 'project' AND EXISTS (
        SELECT FROM project_views v JOIN records r USING (owner_id, id, kind)
        WHERE v.owner_id = $1 AND v.project_id = $2 AND r.deleted_at IS NULL AND r.updated_at > $4
    ) THEN 'views' END,
    CASE WHEN $3 = 'project' AND EXISTS (
        SELECT FROM project_fields f JOIN records r USING (owner_id, id, kind)
        WHERE f.owner_id = $1 AND f.project_id = $2 AND r.deleted_at IS NULL AND r.updated_at > $4
    ) THEN 'custom fields' END,
    CASE WHEN $3 = 'project' AND EXISTS (
        SELECT FROM labels l JOIN records r USING (owner_id, id, kind)
        WHERE l.owner_id = $1 AND l.project_id = $2 AND r.deleted_at IS NULL AND r.updated_at > $4
    ) THEN 'labels' END,
    CASE WHEN EXISTS (
        SELECT FROM dependencies d JOIN records r USING (owner_id, id, kind)
        WHERE d.owner_id = $1 AND d.active AND r.deleted_at IS NULL AND r.updated_at > $4
          AND (d.blocker_id = $2 OR d.blocked_id = $2 OR
               d.blocker_id IN (SELECT id FROM work) OR d.blocked_id IN (SELECT id FROM work))
    ) THEN 'dependencies' END
], NULL)";

pub(super) async fn check_creation(
    tx: &mut Transaction<'_, Postgres>,
    edit: Edit,
    kind: &'static str,
    since: Timestamp,
) -> DomainResult<()> {
    let blockers: Vec<String> = sqlx::query_scalar(BLOCKERS)
        .bind(edit.owner)
        .bind(edit.id)
        .bind(kind)
        .bind(since.as_microsecond())
        .fetch_one(&mut **tx)
        .await
        .map_err(|error| DomainError::internal("database.mcp.undo.check.failed", error))?;
    guard_creation_undo(&blockers)
}
