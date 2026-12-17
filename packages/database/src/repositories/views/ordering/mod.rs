//! Writers hold the project lock shared by every work mutation, then the view,
//! then the moving task and supplied anchors in ID order. SQLite reserves its
//! writer before the first read. A single transaction covers rank, field values and progress.

mod aggregates;
mod filter;
mod sort;
mod sql;
pub(super) mod wip;

use milestones_core::{
    ColumnLane, ColumnValue, DomainError, DomainResult, Edit, FieldValue, PaginatedResult,
    PaginationOptions, ProjectView, Record, RoadmapEdit, TaskFilter, TaskMove, TaskPositions,
    TaskStatus, ViewFilter, ViewSort, WorkHeader,
};
use sqlx::{Postgres, QueryBuilder, Sqlite, Transaction};
use uuid::Uuid;

use crate::repositories::record::HeaderRow;
use crate::repositories::views::row::{SortRow, ViewRow};
use crate::repositories::views::sql::SETTINGS;
use crate::repositories::views::{check, write_error};
use crate::repositories::work::{WorkRow, parse_status, status};
use crate::repositories::{
    PgFieldRepository, PgViewRepository, PgWorkRepository, SqliteFieldRepository,
    SqliteViewRepository, SqliteWorkRepository,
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

#[derive(Default)]
struct Lane {
    status: Option<TaskStatus>,
    field: Option<Uuid>,
    option: Option<Uuid>,
    iteration: Option<Uuid>,
}

fn column_value(lane: ColumnLane) -> Option<FieldValue> {
    lane.value.map(|value| match value {
        ColumnValue::Option(id) => FieldValue::SingleSelect(id),
        ColumnValue::Iteration(id) => FieldValue::Iteration(id),
    })
}

impl From<ColumnLane> for Lane {
    fn from(lane: ColumnLane) -> Self {
        Self {
            field: Some(lane.field_id),
            option: match lane.value {
                Some(ColumnValue::Option(id)) => Some(id),
                _ => None,
            },
            iteration: match lane.value {
                Some(ColumnValue::Iteration(id)) => Some(id),
                _ => None,
            },
            ..Self::default()
        }
    }
}

macro_rules! bind_lane {
    ($query:expr, $edit:ident, $project:ident, $lane:ident, $movement:ident) => {
        $query
            .bind($edit.owner)
            .bind($project)
            .bind($edit.id)
            .bind($lane.status.map(status))
            .bind($lane.field)
            .bind($lane.option)
            .bind($lane.iteration)
            .bind($movement.task_id)
    };
}

macro_rules! ordering {
    ($name:ident, $db:ty, $work:ident, $fields:ident, $read:literal) => {
        impl $name {
            // Pages and aggregates must use the same live view scope, saved
            // filter fallback and validation inside their read snapshot.
            async fn resolve_tasks(
                tx: &mut Transaction<'_, $db>,
                owner: Uuid,
                project: Uuid,
                view: Uuid,
                filter: ViewFilter,
            ) -> DomainResult<(TaskSettings, TaskFilter)> {
                let settings = sqlx::query_as::<_, TaskSettings>(SETTINGS)
                    .bind(owner)
                    .bind(project)
                    .bind(view)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(read_error)?
                    .ok_or_else(|| missing(view))?;
                let filter = filter
                    .resolve(&settings.task_filter)
                    .map_err(|err| DomainError::internal("database.views.filter.invalid", err))?;
                Self::validate_filter_fields(tx, owner, project, &filter).await?;
                Ok((settings, filter))
            }

            fn restrict_tasks(
                query: &mut QueryBuilder<$db>,
                owner: Uuid,
                project: Uuid,
                filter: &TaskFilter,
            ) {
                query
                    .push(" WHERE w.kind = 'task' AND r.deleted_at IS NULL AND w.owner_id = ")
                    .push_bind(owner)
                    .push(" AND w.project_id = ")
                    .push_bind(project);
                filter::apply(query, filter, Self::DATE_CAST, Self::NAME_COLLATION);
            }

            pub(super) async fn ordered_tasks(
                &self,
                owner: Uuid,
                project: Uuid,
                view: Uuid,
                filter: ViewFilter,
                page: PaginationOptions,
            ) -> DomainResult<(i64, PaginatedResult<WorkHeader>)> {
                let mut tx = self.pool.begin_with($read).await.map_err(read_error)?;
                let (settings, filter) =
                    Self::resolve_tasks(&mut tx, owner, project, view, filter).await?;
                let sort = ViewSort::try_from(settings.sort)?;
                let cache = filter.clauses().is_empty();
                let mut count = QueryBuilder::<$db>::new("SELECT COUNT(*)");
                count.push(sql::ROWS);
                Self::restrict_tasks(&mut count, owner, project, &filter);
                let total = count
                    .build_query_scalar::<i64>()
                    .persistent(cache)
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(read_error)?;

                let mut tasks = QueryBuilder::<$db>::new(Self::ORDERED);
                tasks.push_bind(view).push(" AND o.task_id = w.id");
                Self::restrict_tasks(&mut tasks, owner, project, &filter);
                sort::apply(&mut tasks, &sort);
                tasks
                    .push(" LIMIT ")
                    .push_bind(i64::from(page.limit))
                    .push(" OFFSET ")
                    .push_bind(i64::from(page.offset));
                let rows = tasks
                    .build_query_as::<WorkRow>()
                    .persistent(cache && sort.is_manual())
                    .fetch_all(&mut *tx)
                    .await
                    .map_err(read_error)?;
                tx.commit().await.map_err(read_error)?;
                Ok((
                    settings.revision,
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
                lane: Lane,
            ) -> DomainResult<bool> {
                let (peers, current, previous, next, previous_rank, next_rank) = bind_lane!(
                    sqlx::query_as(sql::POSITIONS),
                    edit,
                    project,
                    lane,
                    movement
                )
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
                    let result = bind_lane!(sqlx::query(sql::SPACE), edit, project, lane, movement)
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

            async fn lock_view(
                tx: &mut Transaction<'_, $db>,
                project: Uuid,
                edit: Edit,
            ) -> DomainResult<ProjectView> {
                let row = sqlx::query_as::<_, ViewRow>(Self::LOCK_VIEW)
                    .bind(edit.owner)
                    .bind(project)
                    .bind(edit.id)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(write_error)?
                    .ok_or_else(|| missing(edit.id))?;
                ProjectView::try_from(row)
            }

            pub(super) async fn save_dates(
                &self,
                project: Uuid,
                edit: Edit,
                dates: RoadmapEdit,
            ) -> DomainResult<i64> {
                let (mut tx, parent) = self.begin(edit.owner, project).await?;
                let view = Self::lock_view(&mut tx, project, edit).await?;
                let row = sqlx::query_as::<_, WorkRow>(Self::LOCK_DATES)
                    .bind(edit.owner)
                    .bind(project)
                    .bind(dates.task_id)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(write_error)?
                    .ok_or_else(|| DomainError::not_found("Task", dates.task_id.to_string()))?;
                let task = WorkHeader::try_from(row)?;
                let current = task.fields().details.schedule;
                let next = dates.resolve(&parent, &view, edit, &task)?;
                Self::validate_sources(&mut tx, edit.owner, &view, [None; 3]).await?;
                let task_edit = dates.task_edit(edit);
                let start = view.roadmap_start_field_id();
                let end = view.roadmap_end_field_id().filter(|id| Some(*id) != start);
                let mut custom = false;
                for (field, date) in [(start, dates.start), (end, dates.end)] {
                    if let Some(field) = field {
                        let value = date.map(FieldValue::Date);
                        custom |= $fields::write_value_in(
                            &mut tx,
                            project,
                            field,
                            task_edit,
                            value.as_ref(),
                        )
                        .await?;
                    }
                }
                if current != next {
                    let result = sqlx::query(Self::SET_DATES)
                        .bind(edit.owner)
                        .bind(project)
                        .bind(dates.task_id)
                        .bind(next.start().map(|day| day.to_string()))
                        .bind(next.end().map(|day| day.to_string()))
                        .execute(&mut *tx)
                        .await
                        .map_err(write_error)?;
                    check(result.rows_affected())?;
                }
                let revision = $fields::finish_edit(
                    &mut tx,
                    task_edit,
                    current.start() != next.start(),
                    current.end() != next.end(),
                    custom,
                )
                .await?;
                tx.commit().await.map_err(write_error)?;
                Ok(revision)
            }

            pub(super) async fn place_task(
                &self,
                project: Uuid,
                edit: Edit,
                movement: TaskMove,
                column: Option<ColumnLane>,
            ) -> DomainResult<ProjectView> {
                let (mut tx, parent) = self.begin(edit.owner, project).await?;
                let mut view = Self::lock_view(&mut tx, project, edit).await?;
                let (task, current) =
                    Self::lock_tasks(&mut tx, edit.owner, project, movement).await?;
                let lane = if let Some(column) = column {
                    movement.column_destination(&parent, &view, edit, task, column)?;
                    Lane::from(column)
                } else {
                    Lane {
                        status: movement.destination(&parent, &view, edit, task, current)?,
                        ..Lane::default()
                    }
                };
                let status = lane.status;
                if Self::write_order(&mut tx, project, edit, movement, lane).await? {
                    view.advance_revision(edit)?;
                    Self::save_record(&mut tx, edit, &view).await?;
                    if let Some(column) = column {
                        let value = column_value(column);
                        $fields::set_value_in(
                            &mut tx,
                            project,
                            column.field_id,
                            movement.task_edit(edit),
                            value.as_ref(),
                        )
                        .await?;
                    } else if let Some(next) = status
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
    PgFieldRepository,
    "BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY"
);
ordering!(
    SqliteViewRepository,
    Sqlite,
    SqliteWorkRepository,
    SqliteFieldRepository,
    "BEGIN"
);
