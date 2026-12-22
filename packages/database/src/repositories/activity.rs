use async_trait::async_trait;
use jiff::Timestamp;
use milestones_core::{
    Activity, ActivityAction, ActivitySource, DomainError, DomainResult, PaginatedResult,
    PaginationOptions, WorkParent,
};
use sqlx::PgPool;
use uuid::Uuid;

const ACTIVITY_COUNT: &str = "SELECT
    (SELECT COUNT(*) FROM record_activity WHERE owner_id = $1 AND record_id = $2 AND kind = $3)
    FROM records WHERE owner_id = $1 AND id = $2 AND kind = $3
      AND (kind NOT IN ('task','subtask') OR EXISTS (
          SELECT 1 FROM work_items w WHERE w.owner_id = $1 AND w.id = $2
            AND w.project_id = $4 AND w.parent_id IS NOT DISTINCT FROM $5)
        OR (deleted_at IS NOT NULL
          AND NOT EXISTS (SELECT 1 FROM work_items w WHERE w.owner_id = $1 AND w.id = $2)
          AND EXISTS (
          SELECT 1 FROM deleted_work_scope d WHERE d.owner_id = $1 AND d.id = $2
            AND d.kind = $3 AND d.project_id = $4 AND d.parent_id IS NOT DISTINCT FROM $5)))";
const ACTIVITY: &str = "SELECT revision,
    revision = (SELECT revision_base+1 FROM records WHERE owner_id=$1 AND id=$2) AS created,
    occurred_at, user_id, source, title, description, icon,
    color, sort_order, goal_link, readme, start_date, end_date, archived, status, progress, views, deleted,
    priority, estimate, tracked_minutes, fields, custom_fields, links, assignees, project
    FROM record_activity WHERE owner_id = $1 AND record_id = $2 AND kind = $3
    ORDER BY revision LIMIT $4 OFFSET $5";

// The project lock protects this selection until the cascade completes. Log only
// live work before deletion, even when older tombstones have the same timestamp.
// A NULL parent selects the entire project. A task ID selects its direct children.
pub(crate) const CASCADE: &str =
    "INSERT INTO record_activity (owner_id, record_id, kind, user_id, revision, occurred_at, deleted)
     SELECT r.owner_id, r.id, r.kind, $5, r.revision + 1, $4, TRUE
     FROM records r JOIN work_items w USING (owner_id, id, kind)
     WHERE r.owner_id = $1 AND w.project_id = $2 AND (w.parent_id = $3 OR $3 IS NULL)
       AND r.deleted_at IS NULL AND r.updated_at <= $4 AND r.revision < 9223372036854775807";

pub(crate) fn activity_error(error: sqlx::Error) -> DomainError {
    DomainError::internal("database.activity.failed", error)
}

#[derive(sqlx::FromRow)]
struct ActivityRow {
    created: bool,
    revision: i64,
    user_id: Uuid,
    source: Option<String>,
    occurred_at: i64,
    title: bool,
    description: bool,
    icon: bool,
    color: bool,
    sort_order: bool,
    goal_link: bool,
    readme: bool,
    start_date: bool,
    end_date: bool,
    archived: bool,
    status: bool,
    progress: bool,
    views: bool,
    fields: bool,
    custom_fields: bool,
    links: bool,
    assignees: bool,
    project: bool,
    priority: bool,
    estimate: bool,
    tracked_minutes: bool,
    deleted: bool,
}

impl TryFrom<ActivityRow> for Activity {
    type Error = DomainError;

    fn try_from(row: ActivityRow) -> DomainResult<Self> {
        let action = if row.deleted {
            ActivityAction::Deleted
        } else if row.created {
            ActivityAction::Created
        } else {
            ActivityAction::Updated
        };
        let changed_fields = [
            (row.title, "title"),
            (row.description, "description"),
            (row.icon, "icon"),
            (row.color, "color"),
            (row.sort_order, "order"),
            (row.goal_link, "goalId"),
            (row.readme, "readme"),
            (row.start_date, "start"),
            (row.end_date, "end"),
            (row.archived, "archived"),
            (row.status, "status"),
            (row.progress, "progress"),
            (row.views, "views"),
            (row.fields, "fields"),
            (row.custom_fields, "customFields"),
            (row.links, "links"),
            (row.assignees, "assignees"),
            (row.project, "projectId"),
            (row.priority, "priority"),
            (row.estimate, "estimate"),
            (row.tracked_minutes, "trackedMinutes"),
            (row.deleted, "deletedAt"),
        ]
        .into_iter()
        .filter_map(|(changed, name)| changed.then_some(name))
        .collect();
        Ok(Self {
            revision: row.revision,
            user_id: row.user_id,
            source: match row.source.as_deref() {
                Some("taskies") => Some(ActivitySource::Taskies),
                None => None,
                Some(_) => {
                    return Err(DomainError::internal(
                        "database.activity.source.invalid",
                        "Invalid activity source",
                    ));
                }
            },
            occurred_at: Timestamp::from_microsecond(row.occurred_at)
                .map_err(|err| DomainError::internal("database.activity.time.invalid", err))?,
            action,
            changed_fields,
        })
    }
}

#[async_trait]
pub(crate) trait ActivityReader {
    async fn history(
        &self,
        owner: Uuid,
        id: Uuid,
        kind: &'static str,
        parent: Option<WorkParent>,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Activity>>;
}

#[async_trait]
impl ActivityReader for PgPool {
    async fn history(
        &self,
        owner: Uuid,
        id: Uuid,
        kind: &'static str,
        parent: Option<WorkParent>,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Activity>> {
        let total = sqlx::query_scalar::<_, i64>(ACTIVITY_COUNT)
            .bind(owner)
            .bind(id)
            .bind(kind)
            .bind(parent.map(WorkParent::project_id))
            .bind(parent.and_then(WorkParent::task_id))
            .fetch_optional(self)
            .await
            .map_err(activity_error)?
            .ok_or_else(|| DomainError::not_found(kind, id.to_string()))?;
        // Append-only revision order keeps this prefix stable across concurrent writes.
        let offset = i64::from(page.offset);
        let limit = i64::from(page.limit).min((total - offset).max(0));
        let rows = sqlx::query_as::<_, ActivityRow>(ACTIVITY)
            .bind(owner)
            .bind(id)
            .bind(kind)
            .bind(limit)
            .bind(offset)
            .fetch_all(self)
            .await
            .map_err(activity_error)?;
        Ok(PaginatedResult {
            items: rows
                .into_iter()
                .map(Activity::try_from)
                .collect::<DomainResult<_>>()?,
            total: u64::try_from(total)
                .map_err(|err| DomainError::internal("database.activity.count.invalid", err))?,
        })
    }
}
