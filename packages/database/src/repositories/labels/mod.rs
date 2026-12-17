//! Lock the project (when applicable), then the label, then assignment records by
//! ID. Shared label removal never takes a project lock. Hierarchy deletion holds the
//! project exclusively and needs no shared-label lock. SQLite obtains its writer first.

pub(crate) mod row;
mod sql;

use async_trait::async_trait;
use milestones_core::{
    DomainError, DomainResult, Edit, Label, LabelAssignment, LabelRepository, LabelScope,
    PaginatedResult, PaginationOptions, Record, WorkParent, WorkScope,
};
use sqlx::{Pool, Postgres, Sqlite, Transaction};
use uuid::Uuid;

use crate::repositories::labels::row::{AssignmentRow, LabelRow, color, invalid, scope};
use crate::repositories::record::{stale, validate_create, validate_save};
use crate::repositories::search::SearchWriter;
use crate::repositories::work_scope::{TARGET, scoped};

fn write_error(error: sqlx::Error) -> DomainError {
    if error
        .as_database_error()
        .is_some_and(|err| err.is_unique_violation())
    {
        DomainError::business_rule("The record ID is already in use.", "DUPLICATE_ID")
    } else {
        DomainError::internal("database.labels.write.failed", error)
    }
}

fn missing(work: WorkScope) -> DomainError {
    DomainError::not_found("Work item", work.item_id.to_string())
}

fn missing_link(edit: Edit) -> DomainError {
    DomainError::not_found("Label assignment", edit.id.to_string())
}

fn check_count(live: i64, removed: u64) -> DomainResult<()> {
    if u64::try_from(live).ok() != Some(removed) {
        return Err(stale());
    }
    Ok(())
}

macro_rules! fields {
    ($query:expr,$label:ident) => {
        $query
            .bind($label.id())
            .bind($label.record().owner())
            .bind($label.scope().project_id())
            .bind($label.name())
            .bind(color($label))
            .bind($label.description())
    };
}

#[derive(Clone, Copy)]
enum Removal {
    Project,
    Work(Uuid),
    Label,
}

macro_rules! removal {
    ($query:expr,$edit:ident,$path:ident) => {{
        let (project, work, label) = match $path {
            Removal::Project => (Some($edit.id), None, None),
            Removal::Work(project) => (Some(project), Some($edit.id), None),
            Removal::Label => (None, None, Some($edit.id)),
        };
        $query
            .bind($edit.owner)
            .bind(project)
            .bind(work)
            .bind(label)
    }};
}

pub(crate) trait LabelCascade {
    async fn delete_project_labels(&mut self, edit: Edit) -> DomainResult<()>;
    async fn delete_work_labels(&mut self, edit: Edit, project_id: Uuid) -> DomainResult<()>;
}

macro_rules! label_repository {
    ($name:ident,$db:ty,$begin:literal,$share:literal,$update:literal) => {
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
                project: Option<Uuid>,
            ) -> DomainResult<Transaction<'static, $db>> {
                let mut tx = self.pool.begin_with($begin).await.map_err(write_error)?;
                if let Some(id) = project {
                    sqlx::query(concat!(
                        "SELECT r.id FROM records r JOIN projects p USING (owner_id, id, kind)
                         WHERE r.owner_id = $1 AND r.id = $2 AND r.deleted_at IS NULL ",
                        $share
                    ))
                    .bind(owner)
                    .bind(id)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(write_error)?
                    .ok_or_else(|| DomainError::not_found("Project", id.to_string()))?;
                }
                Ok(tx)
            }

            async fn check_link(
                tx: &mut Transaction<'_, $db>,
                owner: Uuid,
                work: WorkScope,
                label_id: Uuid,
            ) -> DomainResult<()> {
                let project = sqlx::query_scalar::<_, Option<Uuid>>(concat!(
                    "SELECT l.project_id FROM labels l JOIN records r USING (owner_id, id, kind)
                     WHERE r.owner_id = $1 AND r.id = $2 AND r.deleted_at IS NULL ",
                    $share
                ))
                .bind(owner)
                .bind(label_id)
                .fetch_optional(&mut **tx)
                .await
                .map_err(write_error)?
                .ok_or_else(|| DomainError::not_found("Label", label_id.to_string()))?;
                let live = scoped!(sqlx::query_scalar::<_, bool>(TARGET), owner, work)
                    .fetch_one(&mut **tx)
                    .await
                    .map_err(write_error)?;
                if !live {
                    return Err(missing(work));
                }
                scope(project).require_project(work.parent.project_id())
            }

            async fn insert(
                tx: &mut Transaction<'_, $db>,
                record: &Record,
                kind: &str,
            ) -> DomainResult<()> {
                sqlx::query(sql::INSERT_RECORD)
                    .bind(record.id())
                    .bind(record.owner())
                    .bind(kind)
                    .bind(record.created_at().as_microsecond())
                    .execute(&mut **tx)
                    .await
                    .map_err(write_error)?;
                Ok(())
            }

            async fn advance(
                tx: &mut Transaction<'_, $db>,
                edit: Edit,
                record: &Record,
                kind: &str,
            ) -> DomainResult<()> {
                validate_save(edit, record, kind)?;
                let changed = sqlx::query(sql::SAVE_RECORD)
                    .bind(edit.at.as_microsecond())
                    .bind(record.deleted_at().map(|at| at.as_microsecond()))
                    .bind(edit.owner)
                    .bind(edit.id)
                    .bind(kind)
                    .bind(edit.expected_revision)
                    .bind(record.created_at().as_microsecond())
                    .execute(&mut **tx)
                    .await
                    .map_err(write_error)?;
                if changed.rows_affected() != 1 {
                    return Err(stale());
                }
                Ok(())
            }

            async fn remove_links(
                tx: &mut Transaction<'_, $db>,
                edit: Edit,
                path: Removal,
            ) -> DomainResult<()> {
                let live = removal!(
                    sqlx::query_scalar::<_, i64>(concat!(
                        "SELECT COUNT(*) FROM (
                       SELECT r.id FROM records r WHERE r.owner_id = $1 AND r.deleted_at IS NULL
                         AND r.id IN (SELECT a.id",
                        sql::affected!(),
                        ")
                       ORDER BY r.id ",
                        $update,
                        ") locked"
                    )),
                    edit,
                    path
                )
                .fetch_one(&mut **tx)
                .await
                .map_err(write_error)?;
                let changed = removal!(sqlx::query(sql::DELETE_LINKS), edit, path)
                    .bind(edit.at.as_microsecond())
                    .execute(&mut **tx)
                    .await
                    .map_err(write_error)?;
                check_count(live, changed.rows_affected())
            }

            async fn page(
                &self,
                owner: Uuid,
                project: Option<Uuid>,
                include_shared: bool,
                page: PaginationOptions,
            ) -> DomainResult<PaginatedResult<Label>> {
                let rows = sqlx::query_as::<_, LabelRow>(sql::LIST)
                    .bind(owner)
                    .bind(project)
                    .bind(include_shared)
                    .bind(i64::from(page.limit))
                    .bind(i64::from(page.offset));
                let count = sqlx::query_scalar::<_, i64>(sql::COUNT)
                    .bind(owner)
                    .bind(project)
                    .bind(include_shared);
                let (rows, total) =
                    tokio::try_join!(rows.fetch_all(&self.pool), count.fetch_optional(&self.pool))
                        .map_err(|err| DomainError::internal("database.labels.list.failed", err))?;
                let total = total.ok_or_else(|| match project {
                    Some(id) => DomainError::not_found("Project", id.to_string()),
                    None => invalid("missing shared label count"),
                })?;
                Ok(PaginatedResult {
                    items: rows
                        .into_iter()
                        .map(Label::try_from)
                        .collect::<DomainResult<_>>()?,
                    total: u64::try_from(total).map_err(invalid)?,
                })
            }
        }

        impl LabelCascade for Transaction<'_, $db> {
            async fn delete_project_labels(&mut self, edit: Edit) -> DomainResult<()> {
                let live = sqlx::query_scalar::<_, i64>(sql::PROJECT_LABELS)
                    .bind(edit.owner)
                    .bind(edit.id)
                    .fetch_one(&mut **self)
                    .await
                    .map_err(write_error)?;
                let changed = sqlx::query(sql::DELETE_LABELS)
                    .bind(edit.owner)
                    .bind(edit.id)
                    .bind(edit.at.as_microsecond())
                    .execute(&mut **self)
                    .await
                    .map_err(write_error)?;
                check_count(live, changed.rows_affected())?;
                $name::remove_links(self, edit, Removal::Project).await
            }

            async fn delete_work_labels(
                &mut self,
                edit: Edit,
                project_id: Uuid,
            ) -> DomainResult<()> {
                $name::remove_links(self, edit, Removal::Work(project_id)).await
            }
        }

        #[async_trait]
        impl LabelRepository for $name {
            async fn create(&self, owner: Uuid, label: &Label) -> DomainResult<()> {
                validate_create(owner, label.record(), "label")?;
                let mut tx = self.begin(owner, label.scope().project_id()).await?;
                Self::insert(&mut tx, label.record(), "label").await?;
                fields!(sqlx::query(sql::INSERT), label)
                    .execute(&mut *tx)
                    .await
                    .map_err(write_error)?;
                tx.index_label(label).await?;
                tx.commit().await.map_err(write_error)
            }

            async fn get(&self, owner: Uuid, id: Uuid) -> DomainResult<Option<Label>> {
                let row = sqlx::query_as::<_, LabelRow>(sql::GET)
                    .bind(owner)
                    .bind(id)
                    .fetch_optional(&self.pool)
                    .await
                    .map_err(|err| DomainError::internal("database.labels.get.failed", err))?;
                row.map(Label::try_from).transpose()
            }

            async fn list(
                &self,
                owner: Uuid,
                scope: LabelScope,
                page: PaginationOptions,
            ) -> DomainResult<PaginatedResult<Label>> {
                self.page(owner, scope.project_id(), false, page).await
            }

            async fn available(
                &self,
                owner: Uuid,
                project_id: Uuid,
                page: PaginationOptions,
            ) -> DomainResult<PaginatedResult<Label>> {
                self.page(owner, Some(project_id), true, page).await
            }

            async fn save(&self, edit: Edit, label: &Label) -> DomainResult<()> {
                let mut tx = self.begin(edit.owner, label.scope().project_id()).await?;
                Self::advance(&mut tx, edit, label.record(), "label").await?;
                let changed = fields!(sqlx::query(sql::UPDATE), label)
                    .execute(&mut *tx)
                    .await
                    .map_err(write_error)?;
                if changed.rows_affected() != 1 {
                    return Err(stale());
                }
                if label.record().is_deleted() {
                    Self::remove_links(&mut tx, edit, Removal::Label).await?;
                }
                tx.index_label(label).await?;
                tx.commit().await.map_err(write_error)
            }

            async fn assign(&self, owner: Uuid, assignment: &LabelAssignment) -> DomainResult<()> {
                validate_create(owner, assignment.record(), "label assignment")?;
                let work = assignment.scope();
                let mut tx = self.begin(owner, Some(work.parent.project_id())).await?;
                Self::check_link(&mut tx, owner, work, assignment.label_id()).await?;
                Self::insert(&mut tx, assignment.record(), "label_assignment").await?;
                let kind = match work.parent {
                    WorkParent::Project(_) => "task",
                    WorkParent::Task { .. } => "subtask",
                };
                let inserted = sqlx::query(sql::ASSIGN)
                    .bind(assignment.id())
                    .bind(owner)
                    .bind(assignment.label_id())
                    .bind(work.parent.project_id())
                    .bind(work.item_id)
                    .bind(kind)
                    .execute(&mut *tx)
                    .await
                    .map_err(write_error)?;
                if inserted.rows_affected() == 0 {
                    return Err(DomainError::business_rule(
                        "This label is already assigned.",
                        "DUPLICATE_ASSIGNMENT",
                    ));
                }
                tx.commit().await.map_err(write_error)
            }

            async fn assignments(
                &self,
                owner: Uuid,
                work: WorkScope,
                page: PaginationOptions,
            ) -> DomainResult<PaginatedResult<LabelAssignment>> {
                let rows = scoped!(
                    sqlx::query_as::<_, AssignmentRow>(sql::ASSIGNMENTS),
                    owner,
                    work
                )
                .bind(i64::from(page.limit))
                .bind(i64::from(page.offset));
                let count = scoped!(sqlx::query_scalar::<_, i64>(sql::LINK_COUNT), owner, work);
                let (rows, total) =
                    tokio::try_join!(rows.fetch_all(&self.pool), count.fetch_optional(&self.pool))
                        .map_err(|err| {
                            DomainError::internal("database.labels.assignments.failed", err)
                        })?;
                let total = total.ok_or_else(|| missing(work))?;
                Ok(PaginatedResult {
                    items: rows
                        .into_iter()
                        .map(|row| row.restore(work))
                        .collect::<DomainResult<_>>()?,
                    total: u64::try_from(total).map_err(invalid)?,
                })
            }

            async fn unassign(&self, work: WorkScope, edit: Edit) -> DomainResult<()> {
                let mut tx = self
                    .begin(edit.owner, Some(work.parent.project_id()))
                    .await?;
                let label_id = sqlx::query_scalar::<_, Uuid>(sql::LINK_LABEL)
                    .bind(edit.owner)
                    .bind(work.parent.project_id())
                    .bind(work.item_id)
                    .bind(edit.id)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(write_error)?
                    .ok_or_else(|| missing_link(edit))?;
                Self::check_link(&mut tx, edit.owner, work, label_id).await?;
                let row = sqlx::query_as::<_, AssignmentRow>(concat!(
                    "SELECT r.id, r.owner_id, r.created_at, r.updated_at, r.revision, a.label_id
                     FROM label_assignments a JOIN records r USING (owner_id, id, kind)
                     WHERE r.owner_id = $1 AND r.id = $2 AND r.deleted_at IS NULL ",
                    $update
                ))
                .bind(edit.owner)
                .bind(edit.id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(write_error)?
                .ok_or_else(|| missing_link(edit))?;
                let mut assignment = row.restore(work)?;
                assignment.delete(edit)?;
                Self::advance(&mut tx, edit, assignment.record(), "label_assignment").await?;
                tx.commit().await.map_err(write_error)
            }
        }
    };
}

label_repository!(
    PgLabelRepository,
    Postgres,
    "BEGIN",
    "FOR SHARE OF r",
    "FOR UPDATE OF r"
);
label_repository!(SqliteLabelRepository, Sqlite, "BEGIN IMMEDIATE", "", "");
