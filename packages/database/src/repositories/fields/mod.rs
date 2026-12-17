//! Serialize membership and definition changes on the live project record.
//! Read archive state in a fresh statement after waiting for the project lock.
mod sql;

use crate::repositories::record::{HeaderRow, stale};
use async_trait::async_trait;
use milestones_core::{
    DomainError, DomainResult, Edit, FieldChange, FieldRepository, FieldType, NewField,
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
        let field_type = match row.field_type.as_str() {
            "text" => FieldType::Text,
            "number" => FieldType::Number,
            "date" => FieldType::Date,
            _ => return Err(invalid("field_type")),
        };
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
    ($name:ident,$db:ty,$begin:literal,$lock:literal) => {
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
                check(result.rows_affected())
            }
        }

        #[async_trait]
        impl FieldRepository for $name {
            async fn list(
                &self,
                owner: Uuid,
                project: Uuid,
                page: PaginationOptions,
            ) -> DomainResult<PaginatedResult<ProjectField>> {
                let rows = sqlx::query_as::<_, FieldRow>(sql::LIST)
                    .bind(owner)
                    .bind(project)
                    .bind(i64::from(page.limit))
                    .bind(i64::from(page.offset));
                let count = sqlx::query_scalar::<_, i64>(sql::TOTAL)
                    .bind(owner)
                    .bind(project);
                let (rows, total) =
                    tokio::try_join!(rows.fetch_all(&self.pool), count.fetch_optional(&self.pool))
                        .map_err(|err| DomainError::internal("database.fields.list.failed", err))?;
                let total = total.ok_or_else(|| missing(project))?;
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

field_repository!(PgFieldRepository, Postgres, "BEGIN", "FOR UPDATE");
field_repository!(SqliteFieldRepository, Sqlite, "BEGIN IMMEDIATE", "");
