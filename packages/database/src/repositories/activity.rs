use async_trait::async_trait;
use jiff::Timestamp;
use milestones_core::{
    Activity, ActivityAction, DomainError, DomainResult, PaginatedResult, PaginationOptions,
};
use sqlx::{PgPool, SqlitePool};
use uuid::Uuid;

const ACTIVITY_COUNT: &str = "SELECT
    (SELECT COUNT(*) FROM record_activity WHERE owner_id = $1 AND record_id = $2 AND kind = $3)
    FROM records WHERE owner_id = $1 AND id = $2 AND kind = $3";
const ACTIVITY: &str = "SELECT revision, occurred_at, user_id, title, description, icon,
    color, sort_order, goal_link, readme, start_date, end_date, archived, status, progress, views, deleted
    FROM record_activity WHERE owner_id = $1 AND record_id = $2 AND kind = $3
    ORDER BY revision LIMIT $4 OFFSET $5";

pub(crate) fn activity_error(error: sqlx::Error) -> DomainError {
    DomainError::internal("database.activity.failed", error)
}

#[derive(sqlx::FromRow)]
struct ActivityRow {
    revision: i64,
    user_id: Uuid,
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
    deleted: bool,
}

impl TryFrom<ActivityRow> for Activity {
    type Error = DomainError;

    fn try_from(row: ActivityRow) -> DomainResult<Self> {
        let action = if row.deleted {
            ActivityAction::Deleted
        } else if row.revision == 1 {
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
            (row.deleted, "deletedAt"),
        ]
        .into_iter()
        .filter_map(|(changed, name)| changed.then_some(name))
        .collect();
        Ok(Self {
            revision: row.revision,
            user_id: row.user_id,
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
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Activity>>;
}

macro_rules! reader {
    ($pool:ty) => {
        #[async_trait]
        impl ActivityReader for $pool {
            async fn history(
                &self,
                owner: Uuid,
                id: Uuid,
                kind: &'static str,
                page: PaginationOptions,
            ) -> DomainResult<PaginatedResult<Activity>> {
                let total = sqlx::query_scalar::<_, i64>(ACTIVITY_COUNT)
                    .bind(owner)
                    .bind(id)
                    .bind(kind)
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
                    total: u64::try_from(total).map_err(|err| {
                        DomainError::internal("database.activity.count.invalid", err)
                    })?,
                })
            }
        }
    };
}

reader!(PgPool);
reader!(SqlitePool);
