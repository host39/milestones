//! Serialize membership and definition changes on the live project record.
//! Read archive state in a fresh statement after waiting for the project lock.
mod conversion;
mod generation;
pub(crate) mod sql;

use crate::repositories::activity::activity_error;
use crate::repositories::owner::OwnerWrite;
use crate::repositories::record::{HeaderRow, rgb, stale};
use async_trait::async_trait;
use futures_util::TryStreamExt;
use jiff::Timestamp;
use milestones_core::{
    CapturedTasks, DomainError, DomainResult, Edit, FieldChange, FieldImpact, FieldOption,
    FieldRepository, FieldType, FieldValue, Iteration, IterationBatch, IterationSchedule, NewField,
    OptionInput, PaginatedResult, PaginationOptions, ProjectField, Record, TaskFilter,
};
use sqlx::{Pool, Postgres, QueryBuilder, Sqlite, Transaction};
use std::collections::HashSet;
use uuid::Uuid;

#[derive(sqlx::FromRow)]
pub(crate) struct FieldRow {
    #[sqlx(flatten)]
    header: HeaderRow,
    project_id: Uuid,
    title: String,
    field_type: String,
    unit: Option<String>,
    sort_order: i64,
}

fn invalid(error: impl Into<milestones_core::BoxError>) -> DomainError {
    DomainError::internal("database.fields.row.invalid", error)
}

impl TryFrom<FieldRow> for ProjectField {
    type Error = DomainError;
    fn try_from(row: FieldRow) -> DomainResult<Self> {
        let field_type = parse_type(&row.field_type)?;
        Self::restore(
            row.header.record()?,
            row.project_id,
            &row.title,
            field_type,
            row.unit.as_deref(),
            u32::try_from(row.sort_order).map_err(invalid)?,
        )
        .map_err(invalid)
    }
}

fn parse_type(value: &str) -> DomainResult<FieldType> {
    match value {
        "text" => Ok(FieldType::Text),
        "number" => Ok(FieldType::Number),
        "iteration" => Ok(FieldType::Iteration),
        "single_select" => Ok(FieldType::SingleSelect),
        "date" => Ok(FieldType::Date),
        _ => Err(invalid("field_type")),
    }
}

#[derive(sqlx::FromRow)]
struct ValueRow {
    #[sqlx(flatten)]
    header: HeaderRow,
    field_type: String,
    text_value: Option<String>,
    number_value: Option<f64>,
    date_value: Option<String>,
    option_id: Option<Uuid>,
    iteration_id: Option<Uuid>,
}

impl ValueRow {
    fn value(self) -> DomainResult<Option<FieldValue>> {
        match (
            self.text_value,
            self.number_value,
            self.date_value,
            self.option_id,
            self.iteration_id,
        ) {
            (None, None, None, None, Some(id)) => Ok(Some(FieldValue::Iteration(id))),
            (None, None, None, Some(id), None) => Ok(Some(FieldValue::SingleSelect(id))),
            (None, None, None, None, None) => Ok(None),
            (Some(text), None, None, None, None) => Ok(Some(FieldValue::Text(text))),
            (None, Some(number), None, None, None) => Ok(Some(FieldValue::Number(number))),
            (None, None, Some(date), None, None) => {
                Ok(Some(FieldValue::Date(date.parse().map_err(invalid)?)))
            }
            _ => Err(invalid("field value")),
        }
    }
}

#[derive(sqlx::FromRow)]
struct OptionRow {
    id: Uuid,
    name: String,
    color: i32,
    description: String,
    in_use: bool,
}

#[derive(sqlx::FromRow)]
struct IterationRow {
    id: Uuid,
    ordinal: i32,
    first_date: String,
    last_date: String,
    duration_days: i32,
    name: Option<String>,
}

impl TryFrom<IterationRow> for Iteration {
    type Error = DomainError;
    fn try_from(row: IterationRow) -> DomainResult<Self> {
        Ok(Self {
            id: row.id,
            ordinal: row.ordinal,
            first_date: row.first_date.parse().map_err(invalid)?,
            last_date: row.last_date.parse().map_err(invalid)?,
            duration_days: row.duration_days,
            name: row.name,
        })
    }
}

macro_rules! target {
    ($query:expr,$owner:expr,$project:expr,$task:expr,$field:expr) => {
        $query.bind($owner).bind($project).bind($task).bind($field)
    };
}

pub(crate) fn field_type(kind: FieldType) -> &'static str {
    match kind {
        FieldType::Text => "text",
        FieldType::Number => "number",
        FieldType::Iteration => "iteration",
        FieldType::SingleSelect => "single_select",
        FieldType::Date => "date",
    }
}

fn write_error(error: sqlx::Error) -> DomainError {
    if error
        .as_database_error()
        .is_some_and(|err| err.is_unique_violation())
    {
        DomainError::business_rule("The record ID is already in use.", "DUPLICATE_ID")
    } else {
        DomainError::internal("database.fields.write.failed", error)
    }
}

fn missing(project: Uuid) -> DomainError {
    DomainError::not_found("Project", project.to_string())
}

fn check(rows: u64) -> DomainResult<()> {
    if rows != 1 {
        return Err(stale());
    }
    Ok(())
}

macro_rules! field_repository {
    ($name:ident,$db:ty,$lock:literal,$read:literal) => {
        #[derive(Clone, Debug)]
        pub struct $name {
            pool: Pool<$db>,
        }

        impl $name {
            pub fn new(pool: Pool<$db>) -> Self {
                Self { pool }
            }

            async fn begin(
                &self,
                owner: Uuid,
                id: Uuid,
            ) -> DomainResult<(Transaction<'static, $db>, Record)> {
                let mut tx = self.pool.begin_write(owner).await.map_err(write_error)?;
                let header = sqlx::query_as::<_, HeaderRow>(concat!(
                    "SELECT id, owner_id, created_at, updated_at, revision FROM records
                     WHERE owner_id = $1 AND id = $2 AND kind = 'project' AND deleted_at IS NULL ",
                    $lock
                ))
                .bind(owner)
                .bind(id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(write_error)?
                .ok_or_else(|| missing(id))?
                .record()?;
                let archived = sqlx::query_scalar::<_, bool>(
                    "SELECT archived FROM projects WHERE owner_id = $1 AND id = $2",
                )
                .bind(owner)
                .bind(id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(write_error)?
                .ok_or_else(|| missing(id))?;
                ProjectField::require_edit(header, owner, archived)?;
                Ok((tx, header))
            }

            pub(crate) async fn load_field(
                tx: &mut Transaction<'_, $db>,
                owner: Uuid,
                project: Uuid,
                id: Uuid,
            ) -> DomainResult<ProjectField> {
                let row = sqlx::query_as::<_, FieldRow>(sql::GET)
                    .bind(owner)
                    .bind(project)
                    .bind(id)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(write_error)?
                    .ok_or_else(|| DomainError::not_found("Field", id.to_string()))?;
                ProjectField::try_from(row)
            }

            async fn value_counts(
                tx: &mut Transaction<'_, $db>,
                owner: Uuid,
                project: Uuid,
                field: Uuid,
            ) -> DomainResult<(u64, u64)> {
                let (live, stored) = sqlx::query_as::<_, (i64, i64)>(sql::VALUE_COUNTS)
                    .bind(owner)
                    .bind(project)
                    .bind(field)
                    .fetch_one(&mut **tx)
                    .await
                    .map_err(|err| DomainError::internal("database.fields.count.failed", err))?;
                Ok((u64::try_from(live).map_err(invalid)?, u64::try_from(stored).map_err(invalid)?))
            }

            async fn load_schedule(
                tx: &mut Transaction<'_, $db>,
                owner: Uuid,
                project: Uuid,
                id: Uuid,
            ) -> DomainResult<Option<IterationSchedule>> {
                let row: (Option<i32>, Option<i32>) = sqlx::query_as(
                    "SELECT auto_duration_days, auto_break_days FROM project_fields
                     WHERE owner_id=$1 AND project_id=$2 AND id=$3",
                )
                .bind(owner)
                .bind(project)
                .bind(id)
                .fetch_one(&mut **tx)
                .await
                .map_err(write_error)?;
                match row {
                    (None, None) => Ok(None),
                    (Some(duration), Some(rest)) => IterationSchedule::new(duration, rest).map(Some),
                    _ => Err(invalid("incomplete iteration schedule")),
                }
            }

            async fn last_iteration(
                tx: &mut Transaction<'_, $db>,
                owner: Uuid,
                project: Uuid,
                id: Uuid,
            ) -> DomainResult<Option<Iteration>> {
                sqlx::query_as::<_, IterationRow>(Self::LAST_ITERATION)
                    .bind(owner)
                    .bind(project)
                    .bind(id)
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(write_error)?
                    .map(Iteration::try_from)
                    .transpose()
            }

            pub(crate) async fn set_value_in(
                tx: &mut Transaction<'_, $db>,
                project: Uuid,
                field: Uuid,
                edit: Edit,
                value: Option<&FieldValue>,
            ) -> DomainResult<i64> {
                let changed = Self::write_value_in(tx, project, field, edit, value).await?;
                Self::finish_edit(tx, edit, false, false, changed).await
            }

            /// The caller must finish the task edit once after all field writes.
            pub(crate) async fn write_value_in(
                tx: &mut Transaction<'_, $db>,
                project: Uuid,
                field: Uuid,
                edit: Edit,
                value: Option<&FieldValue>,
            ) -> DomainResult<bool> {
                let row = target!(
                    sqlx::query_as::<_, ValueRow>(Self::LOCK_VALUE),
                    edit.owner,
                    project,
                    edit.id,
                    field
                )
                .fetch_optional(&mut **tx)
                .await
                .map_err(write_error)?
                .ok_or_else(|| DomainError::not_found("Task field", field.to_string()))?;
                let task = row.header.record()?;
                let kind = parse_type(&row.field_type)?;
                let current = row.value()?;
                let next = kind.edit_value(task, edit, current.as_ref(), value)?;
                if next.revision() != task.revision() {
                    let result = if let Some(value) = value {
                        let (text, number, date, option, iteration) = match value {
                            FieldValue::Text(text) => (Some(text.as_str()), None, None, None, None),
                            FieldValue::Number(number) => (None, Some(*number), None, None, None),
                            FieldValue::Date(day) => {
                                (None, None, Some(day.to_string()), None, None)
                            }
                            FieldValue::SingleSelect(id) | FieldValue::Iteration(id) => {
                                let (query, entity, option, iteration) =
                                    if matches!(value, FieldValue::SingleSelect(_)) {
                                        (sql::OPTION, "Field option", Some(*id), None)
                                    } else {
                                        (sql::ITERATION, "Iteration", None, Some(*id))
                                    };
                                let exists = sqlx::query_scalar::<_, bool>(query)
                                    .bind(edit.owner)
                                    .bind(project)
                                    .bind(field)
                                    .bind(*id)
                                    .fetch_one(&mut **tx)
                                    .await
                                    .map_err(write_error)?;
                                if !exists {
                                    return Err(DomainError::not_found(entity, id.to_string()));
                                }
                                (None, None, None, option, iteration)
                            }
                        };
                        target!(
                            sqlx::query(Self::SET_VALUE),
                            edit.owner,
                            project,
                            edit.id,
                            field
                        )
                        .bind(field_type(kind))
                        .bind(text)
                        .bind(number)
                        .bind(date)
                        .bind(option)
                        .bind(iteration)
                        .execute(&mut **tx)
                        .await
                        .map_err(write_error)?
                    } else {
                        target!(
                            sqlx::query(sql::CLEAR_VALUE),
                            edit.owner,
                            project,
                            edit.id,
                            field
                        )
                        .execute(&mut **tx)
                        .await
                        .map_err(write_error)?
                    };
                    check(result.rows_affected())?;
                }
                Ok(next.revision() != task.revision())
            }

            pub(crate) async fn finish_edit(
                tx: &mut Transaction<'_, $db>,
                edit: Edit,
                start: bool,
                end: bool,
                custom: bool,
            ) -> DomainResult<i64> {
                if !start && !end && !custom {
                    return Ok(edit.expected_revision);
                }
                let advanced = sqlx::query(sql::ADVANCE_TASK)
                    .bind(edit.at.as_microsecond())
                    .bind(edit.owner)
                    .bind(edit.id)
                    .bind(edit.expected_revision)
                    .execute(&mut **tx)
                    .await
                    .map_err(write_error)?;
                check(advanced.rows_affected())?;
                sqlx::query(sql::VALUE_ACTIVITY)
                    .bind(edit.owner)
                    .bind(edit.id)
                    .bind(edit.expected_revision + 1)
                    .bind(edit.at.as_microsecond())
                    .bind(start)
                    .bind(end)
                    .bind(custom)
                    .execute(&mut **tx)
                    .await
                    .map_err(activity_error)?;
                Ok(edit.expected_revision + 1)
            }

            async fn check_view_reference(
                tx: &mut Transaction<'_, $db>,
                project: Uuid,
                edit: Edit,
            ) -> DomainResult<()> {
                let used = sqlx::query_scalar::<_, bool>(sql::VIEW_REFERENCE)
                    .bind(edit.owner)
                    .bind(project)
                    .bind(edit.id)
                    .fetch_one(&mut **tx)
                    .await
                    .map_err(write_error)?;
                if used {
                    return Err(DomainError::business_rule(
                        "Clear this field from view settings before deleting it.",
                        "FIELD_IN_USE",
                    ));
                }
                Ok(())
            }

            async fn check_saved_filter(
                tx: &mut Transaction<'_, $db>,
                project: Uuid,
                edit: Edit,
                kind: FieldType,
            ) -> DomainResult<()> {
                let (pattern, message) = match kind {
                    FieldType::Number => (
                        format!("%number.{}:%", edit.id),
                        "Clear this Number field from saved view filters before deleting it.",
                    ),
                    FieldType::Date => (
                        format!("%date.{}%", edit.id),
                        "Clear this Date field from saved view filters before deleting it.",
                    ),
                    _ => return Ok(()),
                };
                let mut rows = sqlx::query_as::<_, (String, i64)>(sql::FILTER_CANDIDATES)
                    .bind(edit.owner)
                    .bind(project)
                    .bind(pattern)
                    .fetch(&mut **tx);
                while let Some((source, micros)) = rows.try_next().await.map_err(write_error)? {
                    // The needle can appear in another qualifier's quoted value.
                    let at = Timestamp::from_microsecond(micros).map_err(invalid)?;
                    let filter = TaskFilter::parse_at(&source, at).map_err(invalid)?;
                    if filter.field_references().any(|reference| reference == (edit.id, kind)) {
                        return Err(DomainError::business_rule(message, "FIELD_IN_USE"));
                    }
                }
                Ok(())
            }

            async fn check_wip_options(
                tx: &mut Transaction<'_, $db>,
                owner: Uuid,
                project: Uuid,
                field: Uuid,
                current: &[FieldOption],
                next: &[FieldOption],
            ) -> DomainResult<()> {
                let removed = current.iter()
                    .filter(|option| !next.iter().any(|choice| choice.id == option.id))
                    .map(|option| option.id).collect::<Vec<_>>();
                if removed.is_empty() {
                    return Ok(());
                }
                let mut query = QueryBuilder::<$db>::new(
                    "SELECT EXISTS (SELECT 1 FROM board_wip_limits l
                    JOIN project_views v ON v.owner_id=l.owner_id AND v.project_id=l.project_id AND v.id=l.view_id
                    JOIN records r ON r.owner_id=v.owner_id AND r.id=v.id AND r.kind=v.kind AND r.deleted_at IS NULL
                    WHERE l.lane_kind='single_select' AND l.owner_id=",
                );
                query.push_bind(owner).push(" AND l.project_id=").push_bind(project)
                    .push(" AND v.board_column_field_id=").push_bind(field).push(" AND l.lane_id IN (");
                let mut ids = query.separated(", ");
                for id in removed {
                    ids.push_bind(id);
                }
                ids.push_unseparated("))");
                if query.build_query_scalar::<bool>().persistent(false).fetch_one(&mut **tx).await.map_err(write_error)? {
                    return Err(DomainError::business_rule("Clear the column's WIP limit before removing the option.", "FIELD_IN_USE"));
                }
                Ok(())
            }

            async fn save_field(
                tx: &mut Transaction<'_, $db>,
                edit: Edit,
                record: &Record,
            ) -> DomainResult<()> {
                let saved = sqlx::query(sql::UPDATE_RECORD)
                    .bind(edit.at.as_microsecond())
                    .bind(record.deleted_at().map(|time| time.as_microsecond()))
                    .bind(edit.owner)
                    .bind(edit.id)
                    .bind(edit.expected_revision)
                    .execute(&mut **tx)
                    .await
                    .map_err(write_error)?;
                check(saved.rows_affected())
            }

            async fn load_options(
                tx: &mut Transaction<'_, $db>,
                owner: Uuid,
                project: Uuid,
                id: Uuid,
            ) -> DomainResult<(ProjectField, Vec<FieldOption>, HashSet<Uuid>)> {
                let field = Self::load_field(tx, owner, project, id).await?;
                let (options, used) = Self::field_options_in(tx, &field, true).await?;
                Ok((field, options, used))
            }

            pub(crate) async fn field_options_in(
                tx: &mut Transaction<'_, $db>,
                field: &ProjectField,
                track_usage: bool,
            ) -> DomainResult<(Vec<FieldOption>, HashSet<Uuid>)> {
                field.require_options()?;
                let query = if track_usage { sql::OPTIONS } else { sql::BOARD_OPTIONS };
                let rows = sqlx::query_as::<_, OptionRow>(query)
                    .bind(field.record().owner())
                    .bind(field.project_id())
                    .bind(field.id())
                    .fetch_all(&mut **tx)
                    .await
                    .map_err(write_error)?;
                let mut options = Vec::with_capacity(rows.len());
                let mut used = HashSet::new();
                for row in rows {
                    if row.in_use {
                        used.insert(row.id);
                    }
                    options.push(FieldOption {
                        id: row.id,
                        name: row.name,
                        description: row.description,
                        color: rgb(Some(row.color))
                            .map_err(invalid)?
                            .ok_or_else(|| invalid("color"))?,
                    });
                }
                Ok((options, used))
            }

            async fn advance(
                tx: &mut Transaction<'_, $db>,
                project: Record,
                edit: Edit,
            ) -> DomainResult<()> {
                let result = sqlx::query(sql::ADVANCE)
                    .bind(edit.at.as_microsecond())
                    .bind(edit.owner)
                    .bind(project.id())
                    .bind(project.revision())
                    .execute(&mut **tx)
                    .await
                    .map_err(write_error)?;
                check(result.rows_affected())?;
                sqlx::query(sql::MEMBERSHIP_ACTIVITY)
                    .bind(edit.owner)
                    .bind(project.id())
                    .bind(project.revision() + 1)
                    .bind(edit.at.as_microsecond())
                    .execute(&mut **tx)
                    .await
                    .map_err(activity_error)?;
                Ok(())
            }
        }

        #[async_trait]
        impl FieldRepository for $name {
            async fn impact(
                &self,
                owner: Uuid,
                project: Uuid,
                id: Uuid,
            ) -> DomainResult<FieldImpact> {
                let read_error = |err| DomainError::internal("database.fields.impact.failed", err);
                let mut tx = self.pool.begin_with($read).await.map_err(read_error)?;
                let field = Self::load_field(&mut tx, owner, project, id).await?;
                let (task_count, stored) = Self::value_counts(&mut tx, owner, project, id).await?;
                // The same read snapshot bounds this query, including retained values.
                let conversion_tasks = if field.can_capture(stored) {
                    let mut tasks = sqlx::query_as::<_, (Uuid, i64)>(sql::CONVERSION_TASKS)
                        .bind(owner)
                        .bind(project)
                        .bind(id)
                        .fetch_all(&mut *tx)
                        .await
                        .map_err(read_error)?;
                    // Ordering in SQL makes SQLite scan the owner's records instead of this field.
                    tasks.sort_unstable();
                    Some(tasks)
                } else {
                    None
                };
                tx.commit().await.map_err(read_error)?;
                Ok(FieldImpact {
                    revision: field.record().revision(),
                    task_count,
                    conversion_tasks,
                })
            }

            async fn convert_text(
                &self,
                project: Uuid,
                edit: Edit,
                tasks: CapturedTasks,
            ) -> DomainResult<ProjectField> {
                self.convert(project, edit, tasks).await
            }

            async fn iteration_schedule(
                &self,
                owner: Uuid,
                project: Uuid,
                id: Uuid,
            ) -> DomainResult<(i64, Option<IterationSchedule>)> {
                let mut tx = self.pool.begin_with($read).await.map_err(write_error)?;
                let field = Self::load_field(&mut tx, owner, project, id).await?;
                field.require_iterations()?;
                let schedule = Self::load_schedule(&mut tx, owner, project, id).await?;
                tx.commit().await.map_err(write_error)?;
                Ok((field.record().revision(), schedule))
            }

            async fn set_iteration_schedule(
                &self,
                project: Uuid,
                edit: Edit,
                schedule: Option<IterationSchedule>,
            ) -> DomainResult<i64> {
                let (mut tx, _) = self.begin(edit.owner, project).await?;
                let field = Self::load_field(&mut tx, edit.owner, project, edit.id).await?;
                let current = Self::load_schedule(&mut tx, edit.owner, project, edit.id).await?;
                let last = Self::last_iteration(&mut tx, edit.owner, project, edit.id).await?;
                let next = field.schedule_revision(edit, current, schedule, last.as_ref())?;
                if current != schedule {
                    Self::save_field(&mut tx, edit, &next).await?;
                    let rows = sqlx::query("UPDATE project_fields SET auto_duration_days=$4, auto_break_days=$5
                        WHERE owner_id=$1 AND project_id=$2 AND id=$3 AND field_type='iteration'")
                        .bind(edit.owner)
                        .bind(project)
                        .bind(edit.id)
                        .bind(schedule.map(IterationSchedule::duration_days))
                        .bind(schedule.map(IterationSchedule::break_days))
                        .execute(&mut *tx)
                        .await
                        .map_err(write_error)?;
                    check(rows.rows_affected())?;
                }
                tx.commit().await.map_err(write_error)?;
                Ok(next.revision())
            }

            async fn iterations(
                &self,
                owner: Uuid,
                project: Uuid,
                id: Uuid,
                page: PaginationOptions,
            ) -> DomainResult<(i64, PaginatedResult<Iteration>)> {
                let mut tx = self.pool.begin_with($read).await.map_err(write_error)?;
                let field = Self::load_field(&mut tx, owner, project, id).await?;
                field.require_iterations()?;
                let last = Self::last_iteration(&mut tx, owner, project, id).await?;
                let total = u64::try_from(last.map_or(0, |item| item.ordinal)).map_err(invalid)?;
                let rows = sqlx::query_as::<_, IterationRow>(Self::ITERATIONS)
                    .bind(owner)
                    .bind(project)
                    .bind(id)
                    .bind(i64::from(page.limit))
                    .bind(i64::from(page.offset))
                    .fetch_all(&mut *tx)
                    .await
                    .map_err(write_error)?;
                tx.commit().await.map_err(write_error)?;
                let items = rows
                    .into_iter()
                    .map(Iteration::try_from)
                    .collect::<DomainResult<Vec<_>>>()?;
                Ok((field.record().revision(), PaginatedResult { items, total }))
            }

            async fn append_iterations(
                &self,
                project: Uuid,
                edit: Edit,
                batch: IterationBatch,
            ) -> DomainResult<(i64, Vec<Iteration>)> {
                let (mut tx, _) = self.begin(edit.owner, project).await?;
                let field = Self::load_field(&mut tx, edit.owner, project, edit.id).await?;
                let last = Self::last_iteration(&mut tx, edit.owner, project, edit.id).await?;
                let (next, items) = field.append_iterations(edit, last.as_ref(), batch)?;
                Self::save_field(&mut tx, edit, &next).await?;
                let mut insert = QueryBuilder::<$db>::new(sql::INSERT_ITERATIONS);
                let mut previous_end = last.map(|item| item.last_date.to_string());
                insert.push_values(&items, |mut row, item| {
                    row.push_bind(edit.owner)
                        .push_bind(project)
                        .push_bind(edit.id)
                        .push_bind(item.id)
                        .push_bind(item.ordinal)
                        .push_bind(item.duration_days)
                        .push_bind(item.first_date.to_string())
                        .push_unseparated(Self::DATE_CAST)
                        .push_bind(item.last_date.to_string())
                        .push_unseparated(Self::DATE_CAST)
                        .push_bind(previous_end.replace(item.last_date.to_string()))
                        .push_unseparated(Self::DATE_CAST);
                });
                insert
                    .build()
                    .execute(&mut *tx)
                    .await
                    .map_err(write_error)?;
                tx.commit().await.map_err(write_error)?;
                Ok((next.revision(), items))
            }

            async fn update_iteration(
                &self,
                project: Uuid,
                edit: Edit,
                iteration: Uuid,
                name: Option<&str>,
                duration_days: i32,
            ) -> DomainResult<(i64, Iteration)> {
                let (mut tx, parent) = self.begin(edit.owner, project).await?;
                let field = Self::load_field(&mut tx, edit.owner, project, edit.id).await?;
                field.require_iterations()?;
                let mut pair = sqlx::query_as::<_, IterationRow>(Self::ITERATION_PAIR)
                    .bind(edit.owner)
                    .bind(project)
                    .bind(edit.id)
                    .bind(iteration)
                    .fetch_all(&mut *tx)
                    .await
                    .map_err(write_error)?
                    .into_iter();
                let row = pair.next()
                    .ok_or_else(|| DomainError::not_found("Iteration", iteration.to_string()))?;
                let mut cycle = Iteration::try_from(row)?;
                let successor = pair.next().filter(|_| cycle.duration_days != duration_days);
                let next_start = successor.as_ref()
                    .map(|row| row.first_date.parse().map_err(invalid))
                    .transpose()?;
                let next = field.update_iteration(parent, edit, &mut cycle, name, duration_days, next_start)?;
                if next.revision() != edit.expected_revision {
                    let result = sqlx::query(Self::UPDATE_ITERATION)
                        .bind(edit.owner)
                        .bind(project)
                        .bind(edit.id)
                        .bind(iteration)
                        .bind(cycle.name.as_deref())
                        .bind(cycle.duration_days)
                        .bind(cycle.last_date.to_string())
                        .bind(successor.as_ref().map(|row| row.id))
                        .execute(&mut *tx)
                        .await
                        .map_err(write_error)?;
                    if result.rows_affected() != 1 + u64::from(successor.is_some()) {
                        return Err(stale());
                    }
                    Self::save_field(&mut tx, edit, &next).await?;
                    Self::advance(&mut tx, parent, edit).await?;
                }
                tx.commit().await.map_err(write_error)?;
                Ok((next.revision(), cycle))
            }

            async fn options(
                &self,
                owner: Uuid,
                project: Uuid,
                field: Uuid,
            ) -> DomainResult<(i64, Vec<FieldOption>)> {
                let mut tx = self.pool.begin_with($read).await.map_err(write_error)?;
                let (field, options, _) =
                    Self::load_options(&mut tx, owner, project, field).await?;
                tx.commit().await.map_err(write_error)?;
                Ok((field.record().revision(), options))
            }

            async fn replace_options(
                &self,
                project: Uuid,
                edit: Edit,
                input: Vec<OptionInput>,
            ) -> DomainResult<(i64, Vec<FieldOption>)> {
                let (mut tx, _) = self.begin(edit.owner, project).await?;
                let (field, current, used) =
                    Self::load_options(&mut tx, edit.owner, project, edit.id).await?;
                let (next, options) = field.replace_options(edit, &current, &used, input)?;
                if next.revision() != edit.expected_revision {
                    Self::check_wip_options(&mut tx, edit.owner, project, edit.id, &current, &options).await?;
                    Self::save_field(&mut tx, edit, &next).await?;
                    sqlx::query(sql::RETIRE)
                        .bind(edit.owner)
                        .bind(project)
                        .bind(edit.id)
                        .execute(&mut *tx)
                        .await
                        .map_err(write_error)?;
                    if !options.is_empty() {
                        let mut insert = QueryBuilder::<$db>::new(sql::INSERT_OPTIONS);
                        insert.push_values((0i32..).zip(&options), |mut row, (order, choice)| {
                            let [red, green, blue] = choice.color;
                            row.push_bind(edit.owner)
                                .push_bind(project)
                                .push_bind(edit.id)
                                .push_bind(choice.id)
                                .push_bind(order)
                                .push_bind(&choice.name)
                                .push_bind(i32::from_be_bytes([0, red, green, blue]))
                                .push_bind(&choice.description);
                        });
                        insert
                            .push(sql::UPDATE_OPTIONS)
                            .build()
                            .execute(&mut *tx)
                            .await
                            .map_err(write_error)?;
                    }
                    sqlx::query(sql::PRUNE)
                        .bind(edit.owner)
                        .bind(project)
                        .bind(edit.id)
                        .execute(&mut *tx)
                        .await
                        .map_err(write_error)?;
                }
                tx.commit().await.map_err(write_error)?;
                Ok((next.revision(), options))
            }

            async fn value(
                &self,
                owner: Uuid,
                project: Uuid,
                task: Uuid,
                field: Uuid,
            ) -> DomainResult<(i64, Option<FieldValue>)> {
                let row = target!(
                    sqlx::query_as::<_, ValueRow>(Self::VALUE),
                    owner,
                    project,
                    task,
                    field
                )
                .fetch_optional(&self.pool)
                .await
                .map_err(write_error)?
                .ok_or_else(|| DomainError::not_found("Task field", field.to_string()))?;
                Ok((row.header.record()?.revision(), row.value()?))
            }

            async fn set_value(
                &self,
                project: Uuid,
                field: Uuid,
                field_revision: i64,
                edit: Edit,
                value: Option<&FieldValue>,
            ) -> DomainResult<i64> {
                let (mut tx, _) = self.begin(edit.owner, project).await?;
                let definition = Self::load_field(&mut tx, edit.owner, project, field).await?;
                if definition.record().revision() != field_revision {
                    return Err(stale());
                }
                let revision = Self::set_value_in(&mut tx, project, field, edit, value).await?;
                tx.commit().await.map_err(write_error)?;
                Ok(revision)
            }

            async fn list(
                &self,
                owner: Uuid,
                project: Uuid,
                page: PaginationOptions,
            ) -> DomainResult<PaginatedResult<ProjectField>> {
                let list_error = |err| DomainError::internal("database.fields.list.failed", err);
                let mut tx = self.pool.begin_with($read).await.map_err(list_error)?;
                let total = sqlx::query_scalar::<_, i64>(sql::TOTAL)
                    .bind(owner)
                    .bind(project)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(list_error)?
                    .ok_or_else(|| missing(project))?;
                let rows = sqlx::query_as::<_, FieldRow>(sql::LIST)
                    .bind(owner)
                    .bind(project)
                    .bind(i64::from(page.limit))
                    .bind(i64::from(page.offset))
                    .fetch_all(&mut *tx)
                    .await
                    .map_err(list_error)?;
                tx.commit().await.map_err(list_error)?;
                Ok(PaginatedResult {
                    items: rows
                        .into_iter()
                        .map(ProjectField::try_from)
                        .collect::<DomainResult<_>>()?,
                    total: u64::try_from(total).map_err(|err| {
                        DomainError::internal("database.fields.count.invalid", err)
                    })?,
                })
            }

            async fn get(
                &self,
                owner: Uuid,
                project: Uuid,
                id: Uuid,
            ) -> DomainResult<Option<ProjectField>> {
                let row = sqlx::query_as::<_, FieldRow>(sql::GET)
                    .bind(owner)
                    .bind(project)
                    .bind(id)
                    .fetch_optional(&self.pool)
                    .await
                    .map_err(|err| DomainError::internal("database.fields.get.failed", err))?;
                row.map(ProjectField::try_from).transpose()
            }

            async fn create(&self, edit: Edit, input: NewField) -> DomainResult<ProjectField> {
                let (mut tx, project) = self.begin(edit.owner, edit.id).await?;
                let (count, last) = sqlx::query_as::<_, (i64, Option<i64>)>(sql::STATS)
                    .bind(edit.owner)
                    .bind(edit.id)
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(write_error)?;
                let field = ProjectField::create(
                    project,
                    edit,
                    input,
                    count,
                    last.map(u32::try_from).transpose().map_err(invalid)?,
                )?;
                sqlx::query(sql::INSERT_RECORD)
                    .bind(field.id())
                    .bind(edit.owner)
                    .bind(edit.at.as_microsecond())
                    .execute(&mut *tx)
                    .await
                    .map_err(write_error)?;
                sqlx::query(sql::INSERT)
                    .bind(field.id())
                    .bind(edit.owner)
                    .bind(edit.id)
                    .bind(field.title())
                    .bind(i64::from(field.order()))
                    .bind(field_type(field.field_type()))
                    .bind(field.unit())
                    .execute(&mut *tx)
                    .await
                    .map_err(write_error)?;
                Self::advance(&mut tx, project, edit).await?;
                tx.commit().await.map_err(write_error)?;
                Ok(field)
            }

            async fn change(
                &self,
                project: Uuid,
                edit: Edit,
                change: FieldChange,
            ) -> DomainResult<ProjectField> {
                let (mut tx, parent) = self.begin(edit.owner, project).await?;
                let mut field = Self::load_field(&mut tx, edit.owner, project, edit.id).await?;
                let live_count = match change {
                    FieldChange::Delete { .. } => {
                        let (live, _) = Self::value_counts(&mut tx, edit.owner, project, edit.id).await?;
                        Some(live)
                    }
                    FieldChange::Update(_) => None,
                };
                field.apply(parent, edit, change, live_count)?;
                let record = field.record();
                if record.revision() != edit.expected_revision {
                    if record.is_deleted() {
                        Self::check_saved_filter(&mut tx, project, edit, field.field_type()).await?;
                    }
                    Self::save_field(&mut tx, edit, record).await?;
                    if record.is_deleted() {
                        Self::check_view_reference(&mut tx, project, edit).await?;
                        Self::advance(&mut tx, parent, edit).await?;
                    } else {
                        let updated = sqlx::query(sql::UPDATE)
                            .bind(edit.id)
                            .bind(edit.owner)
                            .bind(project)
                            .bind(field.title())
                            .bind(i64::from(field.order()))
                            .bind(field.unit())
                            .execute(&mut *tx)
                            .await
                            .map_err(write_error)?;
                        check(updated.rows_affected())?;
                    }
                }
                tx.commit().await.map_err(write_error)?;
                Ok(field)
            }
        }
    };
}

field_repository!(
    PgFieldRepository,
    Postgres,
    "FOR UPDATE",
    "BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY"
);
field_repository!(SqliteFieldRepository, Sqlite, "", "BEGIN");
