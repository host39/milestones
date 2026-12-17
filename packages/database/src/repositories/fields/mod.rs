//! Serialize membership and definition changes on the live project record.
//! Read archive state in a fresh statement after waiting for the project lock.
mod sql;

use crate::repositories::activity::activity_error;
use crate::repositories::record::{HeaderRow, stale};
use async_trait::async_trait;
use milestones_core::{
    DomainError, DomainResult, Edit, FieldChange, FieldRepository, FieldType, FieldValue, NewField,
    PaginatedResult, PaginationOptions, ProjectField, Record,
};
use sqlx::{Pool, Postgres, Sqlite, Transaction};
use uuid::Uuid;

#[derive(sqlx::FromRow)]
struct FieldRow {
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
}

impl ValueRow {
    fn value(self) -> DomainResult<Option<FieldValue>> {
        match (self.text_value, self.number_value, self.date_value) {
            (None, None, None) => Ok(None),
            (Some(text), None, None) => Ok(Some(FieldValue::Text(text))),
            (None, Some(number), None) => Ok(Some(FieldValue::Number(number))),
            (None, None, Some(date)) => Ok(Some(FieldValue::Date(date.parse().map_err(invalid)?))),
            _ => Err(invalid("field value")),
        }
    }
}

macro_rules! target {
    ($query:expr,$owner:expr,$project:expr,$task:expr,$field:expr) => {
        $query.bind($owner).bind($project).bind($task).bind($field)
    };
}

fn field_type(kind: FieldType) -> &'static str {
    match kind {
        FieldType::Text => "text",
        FieldType::Number => "number",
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
    ($name:ident,$db:ty,$begin:literal,$lock:literal,$read:literal) => {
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
                let mut tx = self.pool.begin_with($begin).await.map_err(write_error)?;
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
                edit: Edit,
                value: Option<&FieldValue>,
            ) -> DomainResult<i64> {
                let (mut tx, _) = self.begin(edit.owner, project).await?;
                let row = target!(
                    sqlx::query_as::<_, ValueRow>(Self::LOCK_VALUE),
                    edit.owner,
                    project,
                    edit.id,
                    field
                )
                .fetch_optional(&mut *tx)
                .await
                .map_err(write_error)?
                .ok_or_else(|| DomainError::not_found("Task field", field.to_string()))?;
                let task = row.header.record()?;
                let kind = parse_type(&row.field_type)?;
                let current = row.value()?;
                let next = kind.edit_value(task, edit, current.as_ref(), value)?;
                if next.revision() != task.revision() {
                    let result = if let Some(value) = value {
                        let (text, number, date) = match value {
                            FieldValue::Text(text) => (Some(text.as_str()), None, None),
                            FieldValue::Number(number) => (None, Some(*number), None),
                            FieldValue::Date(day) => (None, None, Some(day.to_string())),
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
                        .execute(&mut *tx)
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
                        .execute(&mut *tx)
                        .await
                        .map_err(write_error)?
                    };
                    check(result.rows_affected())?;
                    let advanced = sqlx::query(sql::ADVANCE_TASK)
                        .bind(edit.at.as_microsecond())
                        .bind(edit.owner)
                        .bind(edit.id)
                        .bind(edit.expected_revision)
                        .execute(&mut *tx)
                        .await
                        .map_err(write_error)?;
                    check(advanced.rows_affected())?;
                    sqlx::query(sql::VALUE_ACTIVITY)
                        .bind(edit.owner)
                        .bind(edit.id)
                        .bind(next.revision())
                        .bind(edit.at.as_microsecond())
                        .execute(&mut *tx)
                        .await
                        .map_err(activity_error)?;
                }
                tx.commit().await.map_err(write_error)?;
                Ok(next.revision())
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
                let row = sqlx::query_as::<_, FieldRow>(sql::GET)
                    .bind(edit.owner)
                    .bind(project)
                    .bind(edit.id)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(write_error)?
                    .ok_or_else(|| DomainError::not_found("Field", edit.id.to_string()))?;
                let mut field = ProjectField::try_from(row)?;
                field.apply(parent, edit, change)?;
                let record = field.record();
                if record.revision() != edit.expected_revision {
                    let saved = sqlx::query(sql::UPDATE_RECORD)
                        .bind(edit.at.as_microsecond())
                        .bind(record.deleted_at().map(|t| t.as_microsecond()))
                        .bind(edit.owner)
                        .bind(edit.id)
                        .bind(edit.expected_revision)
                        .execute(&mut *tx)
                        .await
                        .map_err(write_error)?;
                    check(saved.rows_affected())?;
                    if record.is_deleted() {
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
    "BEGIN",
    "FOR UPDATE",
    "BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY"
);
field_repository!(
    SqliteFieldRepository,
    Sqlite,
    "BEGIN IMMEDIATE",
    "",
    "BEGIN"
);
