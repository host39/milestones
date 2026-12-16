//! Writers hold the project lock shared by every work mutation, then the view,
//! then the moving task and supplied anchors in ID order. SQLite reserves its
//! writer before the first read. A single transaction covers rank and progress.

mod filter;
mod sort;
mod sql;

use milestones_core::{
    DomainError, DomainResult, Edit, PaginatedResult, PaginationOptions, ProjectView, Record,
    TaskMove, TaskPositions, TaskStatus, ViewFilter, ViewSort, WorkHeader,
};
use sqlx::{Postgres, QueryBuilder, Sqlite, Transaction};
use uuid::Uuid;

use crate::repositories::record::HeaderRow;
use crate::repositories::views::row::{SortRow, ViewRow};
use crate::repositories::views::sql::SETTINGS;
use crate::repositories::views::{check, write_error};
use crate::repositories::work::{WorkRow, parse_status, status};
use crate::repositories::{
    PgViewRepository, PgWorkRepository, SqliteViewRepository, SqliteWorkRepository,
};

#[derive(sqlx::FromRow)]
struct TaskSettings {
    revision: i64,
    task_filter: String,
    #[sqlx(flatten)]
    sort: SortRow,
}

#[derive(sqlx::FromRow)]
struct LockedTask {
    #[sqlx(flatten)]
    header: HeaderRow,
    status: String,
}

fn missing(id: Uuid) -> DomainError {
    DomainError::not_found("View", id.to_string())
}

fn read_error(error: sqlx::Error) -> DomainError {
    DomainError::internal("database.views.tasks.failed", error)
}

macro_rules! ordering {
    ($name:ident, $db:ty, $work:ident, $read:literal) => {
        impl $name {
            pub(super) async fn ordered_tasks(
                &self,
                owner: Uuid,
                project: Uuid,
                view: Uuid,
                filter: ViewFilter,
                page: PaginationOptions,
            ) -> DomainResult<(i64, PaginatedResult<WorkHeader>)> {
                let mut tx = self.pool.begin_with($read).await.map_err(read_error)?;
                // The settings, revision, total and page must share a single snapshot.
                let view_settings = sqlx::query_as::<_, TaskSettings>(SETTINGS)
                    .bind(owner)
                    .bind(project)
                    .bind(view)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(read_error)?
                    .ok_or_else(|| missing(view))?;
                let sort = ViewSort::try_from(view_settings.sort)?;
                let filter = filter.resolve(&view_settings.task_filter)
                    .map_err(|err| DomainError::internal("database.views.filter.invalid", err))?;
                let cache = filter.clauses().is_empty();
                let mut count = QueryBuilder::<$db>::new(sql::COUNT);
                count.push_bind(owner).push(" AND w.project_id = ").push_bind(project);
                filter::apply(&mut count, &filter, Self::DATE_CAST, Self::NAME_COLLATION);
                let total = count.build_query_scalar::<i64>()
                    .persistent(cache)
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(read_error)?;

                let mut tasks = QueryBuilder::<$db>::new(Self::ORDERED);
                tasks.push_bind(view)
                    .push(" AND o.task_id = w.id WHERE w.kind = 'task' AND r.deleted_at IS NULL AND w.owner_id = ")
                    .push_bind(owner).push(" AND w.project_id = ").push_bind(project);
                filter::apply(&mut tasks, &filter, Self::DATE_CAST, Self::NAME_COLLATION);
                sort::apply(&mut tasks, &sort);
                tasks.push(" LIMIT ").push_bind(i64::from(page.limit))
                    .push(" OFFSET ").push_bind(i64::from(page.offset));
                let rows = tasks.build_query_as::<WorkRow>()
                    .persistent(cache && sort.is_manual())
                    .fetch_all(&mut *tx)
                    .await
                    .map_err(read_error)?;
                tx.commit().await.map_err(read_error)?;
                Ok((
                    view_settings.revision,
                    PaginatedResult {
                        items: rows
                            .into_iter()
                            .map(WorkHeader::try_from)
                            .collect::<DomainResult<_>>()?,
                        total: u64::try_from(total).map_err(|err| {
                            DomainError::internal("database.views.count.invalid", err)
                        })?,
                    },
                ))
            }

            async fn lock_tasks(
                tx: &mut Transaction<'_, $db>,
                owner: Uuid,
                project: Uuid,
                movement: TaskMove,
            ) -> DomainResult<(Record, TaskStatus)> {
                let tasks = sqlx::query_as::<_, LockedTask>(Self::LOCK_TASKS)
                    .bind(owner)
                    .bind(project)
                    .bind(movement.task_id)
                    .bind(movement.previous_id)
                    .bind(movement.next_id)
                    .fetch_all(&mut **tx)
                    .await
                    .map_err(write_error)?;
                for task in tasks {
                    let record = task.header.record()?;
                    if record.id() == movement.task_id {
                        return Ok((record, parse_status(&task.status)?));
                    }
                }
                Err(DomainError::not_found("Task", movement.task_id.to_string()))
            }

            async fn write_order(
                tx: &mut Transaction<'_, $db>,
                project: Uuid,
                edit: Edit,
                movement: TaskMove,
                lane: Option<TaskStatus>,
            ) -> DomainResult<bool> {
                let lane = lane.map(status);
                let (peers, current, previous, next, previous_rank, next_rank) =
                    sqlx::query_as(sql::POSITIONS)
                        .bind(edit.owner)
                        .bind(project)
                        .bind(edit.id)
                        .bind(lane)
                        .bind(movement.task_id)
                        .bind(movement.previous_id)
                        .bind(movement.next_id)
                        .fetch_one(&mut **tx)
                        .await
                        .map_err(write_error)?;
                let positions = TaskPositions {
                    peers,
                    current,
                    previous,
                    next,
                    previous_rank,
                    next_rank,
                };
                let Some(plan) = movement.placement(positions)? else {
                    return Ok(false);
                };
                if let Some(step) = plan.spacing {
                    let result = sqlx::query(sql::SPACE)
                        .bind(edit.owner)
                        .bind(project)
                        .bind(edit.id)
                        .bind(lane)
                        .bind(movement.task_id)
                        .bind(step)
                        .execute(&mut **tx)
                        .await
                        .map_err(write_error)?;
                    if u64::try_from(peers).ok() != Some(result.rows_affected()) {
                        return Err(crate::repositories::record::stale());
                    }
                }
                let result = sqlx::query(sql::PLACE)
                    .bind(edit.owner)
                    .bind(project)
                    .bind(edit.id)
                    .bind(movement.task_id)
                    .bind(plan.rank)
                    .execute(&mut **tx)
                    .await
                    .map_err(write_error)?;
                check(result.rows_affected())?;
                Ok(true)
            }

            pub(super) async fn place_task(
                &self,
                project: Uuid,
                edit: Edit,
                movement: TaskMove,
            ) -> DomainResult<ProjectView> {
                let (mut tx, parent) = self.begin(edit.owner, project).await?;
                let row = sqlx::query_as::<_, ViewRow>(Self::LOCK_VIEW)
                    .bind(edit.owner)
                    .bind(project)
                    .bind(edit.id)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(write_error)?
                    .ok_or_else(|| missing(edit.id))?;
                let mut view = ProjectView::try_from(row)?;
                let (task, current) =
                    Self::lock_tasks(&mut tx, edit.owner, project, movement).await?;
                let lane = movement.destination(&parent, &view, edit, task, current)?;
                if Self::write_order(&mut tx, project, edit, movement, lane).await? {
                    view.advance_order(edit)?;
                    Self::save_record(&mut tx, edit, &view).await?;
                    if let Some(next) = lane
                        && next != current
                    {
                        $work::move_status(
                            &mut tx,
                            parent.record(),
                            movement.task_edit(edit),
                            &task,
                            current,
                            next,
                        )
                        .await?;
                    }
                }
                tx.commit().await.map_err(write_error)?;
                Ok(view)
            }
        }
    };
}

ordering!(
    PgViewRepository,
    Postgres,
    PgWorkRepository,
    "BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY"
);
ordering!(SqliteViewRepository, Sqlite, SqliteWorkRepository, "BEGIN");
