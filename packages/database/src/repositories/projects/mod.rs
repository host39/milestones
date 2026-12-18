//! Project writers lock the old and new live goals in ID order before the project.
//! PostgreSQL FOR SHARE conflicts with the goal tombstone UPDATE. SQLite takes the
//! writer lock before reading either parent. Work writers lock the live
//! project through commit so a cascade cannot miss a child.

mod row;
mod sql;

use async_trait::async_trait;
use milestones_core::{
    Activity, DomainError, DomainResult, Edit, PaginatedResult, PaginationOptions, ProjectCounts,
    ProjectHeader, ProjectRepository, ProjectScope, ProjectStatus, ProjectView, ViewLayout,
    WeightedProgress,
};
use sqlx::{Pool, Postgres, QueryBuilder, Sqlite, Transaction};
use uuid::Uuid;

use crate::repositories::activity::{ActivityReader, CASCADE, activity_error};
use crate::repositories::attachments::AttachmentCascade;
use crate::repositories::dependencies::DependencyCascade;
use crate::repositories::labels::LabelCascade;
use crate::repositories::owner::OwnerWrite;
use crate::repositories::projects::row::{Counts, WeightedTotals};
pub(crate) use crate::repositories::projects::row::{ProjectRow, parse_status, status};
use crate::repositories::record::{color, stale, validate_create, validate_save};
use crate::repositories::search::SearchWriter;
use crate::repositories::views::ViewWriter;

fn write_error(error: sqlx::Error) -> DomainError {
    if error
        .as_database_error()
        .is_some_and(|err| err.is_unique_violation())
    {
        DomainError::business_rule("The record ID is already in use.", "DUPLICATE_ID")
    } else {
        DomainError::internal("database.projects.write.failed", error)
    }
}

macro_rules! bind_project {
    ($query:expr, $project:ident) => {{
        let fields = $project.fields();
        $query
            .bind($project.id())
            .bind($project.record().owner())
            .bind($project.goal_id())
            .bind(&fields.title)
            .bind(&fields.presentation.description)
            .bind(&fields.readme)
            .bind(&fields.presentation.icon)
            .bind(color(&fields.presentation))
            .bind(fields.archived)
            .bind(status($project.status()))
            .bind(fields.schedule.start().map(|d| d.to_string()))
            .bind(fields.schedule.end().map(|d| d.to_string()))
    }};
}

// Keep native UUID bindings and driver-specific date SQL while sharing the write protocol.
macro_rules! project_repository {
    ($name:ident, $db:ty, $read:literal) => {
        #[derive(Clone, Debug)]
        pub struct $name {
            pool: Pool<$db>,
        }

        impl $name {
            pub fn new(pool: Pool<$db>) -> Self {
                Self { pool }
            }

            fn list_query(
                select: &'static str,
                owner: Uuid,
                scope: &ProjectScope,
                archived: bool,
            ) -> QueryBuilder<$db> {
                let mut query = QueryBuilder::new(select);
                query
                    .push(sql::LIST_SCOPE)
                    .push_bind(owner)
                    .push(" AND p.archived = ")
                    .push_bind(archived);
                match scope {
                    ProjectScope::All => {}
                    ProjectScope::Unassigned => {
                        query.push(" AND p.goal_id IS NULL");
                    }
                    ProjectScope::Goal(id) => {
                        query.push(" AND p.goal_id = ").push_bind(*id);
                    }
                    ProjectScope::Goals(ids) if ids.is_empty() => {
                        query.push(" AND FALSE");
                    }
                    ProjectScope::Goals(ids) => {
                        query.push(sql::LIVE_GOAL).push(" AND p.goal_id IN (");
                        let mut values = query.separated(", ");
                        for &id in ids {
                            values.push_bind(id);
                        }
                        values.push_unseparated(")");
                    }
                }
                query
            }

            async fn begin(
                &self,
                owner: Uuid,
                old: Option<Uuid>,
                new: Option<Uuid>,
            ) -> DomainResult<Transaction<'static, $db>> {
                let mut tx = self.pool.begin_write(owner).await.map_err(write_error)?;
                if old.is_some() || new.is_some() {
                    let live = sqlx::query_scalar::<_, Uuid>(Self::PARENTS)
                        .bind(owner)
                        .bind(old)
                        .bind(new)
                        .fetch_all(&mut *tx)
                        .await
                        .map_err(write_error)?;
                    if old.is_some_and(|id| !live.contains(&id)) {
                        return Err(stale());
                    }
                    if let Some(id) = new
                        && !live.contains(&id)
                    {
                        return Err(DomainError::not_found("Goal", id.to_string()));
                    }
                }
                Ok(tx)
            }

            async fn cascade(tx: &mut Transaction<'_, $db>, edit: Edit) -> DomainResult<()> {
                let live = sqlx::query_scalar::<_, i64>(sql::LIVE_CHILDREN)
                    .bind(edit.owner)
                    .bind(edit.id)
                    .fetch_one(&mut **tx)
                    .await
                    .map_err(write_error)?;
                sqlx::query(CASCADE)
                    .bind(edit.owner)
                    .bind(edit.id)
                    .bind(None::<Uuid>)
                    .bind(edit.at.as_microsecond())
                    .execute(&mut **tx)
                    .await
                    .map_err(activity_error)?;
                let deleted = sqlx::query(sql::DELETE_CHILDREN)
                    .bind(edit.owner)
                    .bind(edit.id)
                    .bind(edit.at.as_microsecond())
                    .execute(&mut **tx)
                    .await
                    .map_err(write_error)?;
                // A newer timestamp or exhausted revision on any live descendant
                // invalidates the entire change, including the project's tombstone.
                if u64::try_from(live).ok() != Some(deleted.rows_affected()) {
                    return Err(stale());
                }
                Ok(())
            }
        }

        #[async_trait]
        impl ProjectRepository for $name {
            async fn create(
                &self,
                owner: Uuid,
                project: &ProjectHeader,
                first: ViewLayout,
            ) -> DomainResult<()> {
                validate_create(owner, project.record(), "project")?;
                if project.status() != ProjectStatus::Open {
                    return Err(DomainError::validation("A new project must be open."));
                }
                let mut tx = self.begin(owner, None, project.goal_id()).await?;
                sqlx::query(sql::INSERT_RECORD)
                    .bind(project.id())
                    .bind(owner)
                    .bind(project.record().created_at().as_microsecond())
                    .execute(&mut *tx)
                    .await
                    .map_err(write_error)?;
                bind_project!(sqlx::query(Self::INSERT), project)
                    .execute(&mut *tx)
                    .await
                    .map_err(write_error)?;
                sqlx::query(sql::CREATED)
                    .bind(project.id())
                    .bind(owner)
                    .bind(project.record().created_at().as_microsecond())
                    .execute(&mut *tx)
                    .await
                    .map_err(activity_error)?;
                for view in ProjectView::defaults(project, first)? {
                    tx.insert_view(&view).await?;
                }
                tx.index_project(project).await?;
                tx.commit().await.map_err(write_error)
            }

            async fn get(&self, owner: Uuid, id: Uuid) -> DomainResult<Option<ProjectHeader>> {
                let row = sqlx::query_as::<_, ProjectRow>(Self::GET)
                    .bind(owner)
                    .bind(id)
                    .fetch_optional(&self.pool)
                    .await
                    .map_err(|err| DomainError::internal("database.projects.get.failed", err))?;
                row.map(ProjectHeader::try_from).transpose()
            }

            async fn activity(
                &self,
                owner: Uuid,
                id: Uuid,
                page: PaginationOptions,
            ) -> DomainResult<PaginatedResult<Activity>> {
                self.pool.history(owner, id, "project", None, page).await
            }

            async fn list(
                &self,
                owner: Uuid,
                scope: ProjectScope,
                archived: bool,
                page: PaginationOptions,
            ) -> DomainResult<PaginatedResult<ProjectHeader>> {
                let failed = |err| DomainError::internal("database.projects.list.failed", err);
                // Keep the total and page on one snapshot, including when a
                // concurrent goal deletion detaches all of its projects.
                let mut tx = self.pool.begin_with($read).await.map_err(failed)?;
                let total: i64 = Self::list_query("SELECT COUNT(*)", owner, &scope, archived)
                    .build_query_scalar()
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(failed)?;
                let rows = Self::list_query(Self::LIST_COLUMNS, owner, &scope, archived)
                    .push(" ORDER BY p.id LIMIT ")
                    .push_bind(i64::from(page.limit))
                    .push(" OFFSET ")
                    .push_bind(i64::from(page.offset))
                    .build_query_as::<ProjectRow>()
                    .fetch_all(&mut *tx)
                    .await
                    .map_err(failed)?;
                tx.commit().await.map_err(failed)?;
                Ok(PaginatedResult {
                    items: rows
                        .into_iter()
                        .map(ProjectHeader::try_from)
                        .collect::<DomainResult<_>>()?,
                    total: u64::try_from(total).map_err(|err| {
                        DomainError::internal("database.projects.count.invalid", err)
                    })?,
                })
            }

            async fn counts(&self, owner: Uuid, goal_id: Uuid) -> DomainResult<ProjectCounts> {
                let row = sqlx::query_as::<_, Counts>(sql::COUNTS)
                    .bind(owner)
                    .bind(goal_id)
                    .fetch_optional(&self.pool)
                    .await
                    .map_err(|err| DomainError::internal("database.projects.counts.failed", err))?
                    .ok_or_else(|| DomainError::not_found("Goal", goal_id.to_string()))?;
                ProjectCounts::try_from(row)
            }

            async fn weighted_progress(
                &self,
                owner: Uuid,
                id: Uuid,
            ) -> DomainResult<Option<WeightedProgress>> {
                let totals = sqlx::query_as::<_, WeightedTotals>(sql::WEIGHTED_PROGRESS)
                    .bind(owner)
                    .bind(id)
                    .fetch_optional(&self.pool)
                    .await
                    .map_err(|err| {
                        DomainError::internal("database.projects.weighted-progress.failed", err)
                    })?
                    .ok_or_else(|| DomainError::not_found("Project", id.to_string()))?;
                WeightedProgress::new(totals.done_points, totals.total_points).map_err(|err| {
                    DomainError::internal("database.projects.weighted-progress.invalid", err)
                })
            }

            async fn save(
                &self,
                edit: Edit,
                previous_goal_id: Option<Uuid>,
                project: &ProjectHeader,
            ) -> DomainResult<()> {
                let record = project.record();
                validate_save(edit, record, "project")?;
                let mut tx = self
                    .begin(edit.owner, previous_goal_id, project.goal_id())
                    .await?;
                let updated = sqlx::query(sql::UPDATE_RECORD)
                    .bind(edit.at.as_microsecond())
                    .bind(record.deleted_at().map(|at| at.as_microsecond()))
                    .bind(edit.owner)
                    .bind(edit.id)
                    .bind(edit.expected_revision)
                    .bind(record.created_at().as_microsecond())
                    .execute(&mut *tx)
                    .await
                    .map_err(write_error)?;
                if updated.rows_affected() != 1 {
                    return Err(stale());
                }
                let entry = bind_project!(sqlx::query(Self::CHANGED), project)
                    .bind(previous_goal_id)
                    .bind(record.revision())
                    .bind(edit.at.as_microsecond())
                    .bind(record.is_deleted())
                    .execute(&mut *tx)
                    .await
                    .map_err(activity_error)?;
                if entry.rows_affected() != 1 {
                    return Err(stale());
                }
                let changed = bind_project!(sqlx::query(Self::UPDATE), project)
                    .bind(previous_goal_id)
                    .execute(&mut *tx)
                    .await
                    .map_err(write_error)?;
                if changed.rows_affected() != 1 {
                    return Err(stale());
                }
                if record.is_deleted() {
                    Self::cascade(&mut tx, edit).await?;
                    sqlx::query(
                        "DELETE FROM view_task_order WHERE owner_id = $1 AND project_id = $2",
                    )
                    .bind(edit.owner)
                    .bind(edit.id)
                    .execute(&mut *tx)
                    .await
                    .map_err(write_error)?;
                    sqlx::query(
                        "DELETE FROM view_visible_fields WHERE owner_id=$1 AND project_id=$2",
                    )
                    .bind(edit.owner)
                    .bind(edit.id)
                    .execute(&mut *tx)
                    .await
                    .map_err(write_error)?;
                    tx.delete_attachments(edit, edit.id, None).await?;
                    tx.delete_project_labels(edit).await?;
                    tx.delete_dependencies(edit, edit.id).await?;
                }
                tx.index_project(project).await?;
                tx.commit().await.map_err(write_error)
            }
        }
    };
}

project_repository!(
    PgProjectRepository,
    Postgres,
    "BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY"
);
project_repository!(SqliteProjectRepository, Sqlite, "BEGIN");
