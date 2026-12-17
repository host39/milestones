//! Additions and redirections take the owner's graph lock before locking old
//! and new projects by ID. Deletions only remove paths. A hierarchy cascade
//! already holds the project lock and takes incident records in ID order,
//! never the graph lock. SQLite acquires its writer before the first read.

pub(crate) mod row;
mod sql;

use async_trait::async_trait;
use milestones_core::{
    Dependency, DependencyRepository, DependencyScheduleWarning, DependencyScope, DomainError,
    DomainResult, Edit, PaginatedResult, PaginationOptions, Record,
};
use sqlx::{Pool, Postgres, Sqlite, Transaction};
use uuid::Uuid;

use crate::repositories::dependencies::row::{
    DependencyRow, ScheduleWarningRow, endpoint, invalid,
};
use crate::repositories::owner::OwnerWrite;
use crate::repositories::record::{stale, validate_create, validate_save};
use crate::repositories::work_scope::{TARGET, scoped};

fn write_error(error: sqlx::Error) -> DomainError {
    DomainError::internal("database.dependencies.write.failed", error)
}

fn missing(id: Uuid) -> DomainError {
    DomainError::not_found("Dependency", id.to_string())
}

fn restore(rows: Vec<DependencyRow>) -> DomainResult<Vec<Dependency>> {
    rows.into_iter().map(Dependency::try_from).collect()
}

macro_rules! fields {
    ($query:expr, $edge:ident) => {{
        let (blocker, blocker_kind) = endpoint($edge.blocker());
        let (blocked, blocked_kind) = endpoint($edge.blocked());
        $query
            .bind($edge.record().owner())
            .bind($edge.id())
            .bind(blocker)
            .bind(blocker_kind)
            .bind(blocked)
            .bind(blocked_kind)
    }};
}

pub(crate) async fn lock_graph(
    tx: &mut Transaction<'_, Postgres>,
    owner: Uuid,
) -> sqlx::Result<()> {
    // "mdep" is separate from Taskies sync locks and single-key rsauth locks.
    const LOCK_CLASS: i32 = i32::from_be_bytes(*b"mdep");
    sqlx::query("SELECT pg_advisory_xact_lock($1, hashtext($2::uuid::text))")
        .bind(LOCK_CLASS)
        .bind(owner)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

impl PgDependencyRepository {
    async fn begin_graph(&self, owner: Uuid) -> DomainResult<Transaction<'static, Postgres>> {
        let mut tx = self.pool.begin_write(owner).await.map_err(write_error)?;
        lock_graph(&mut tx, owner).await.map_err(write_error)?;
        Ok(tx)
    }
}

impl SqliteDependencyRepository {
    async fn begin_graph(&self, owner: Uuid) -> DomainResult<Transaction<'static, Sqlite>> {
        self.pool.begin_write(owner).await.map_err(write_error)
    }
}

pub(crate) trait DependencyCascade {
    async fn delete_dependencies(&mut self, edit: Edit, project: Uuid) -> DomainResult<()>;
}

macro_rules! dependency_repository {
    ($name:ident, $db:ty, $share:literal, $update:literal, $read:literal, $warnings:path, $project_count:path, $project_list:path) => {
        #[derive(Clone, Debug)]
        pub struct $name {
            pool: Pool<$db>,
        }

        impl $name {
            pub fn new(pool: Pool<$db>) -> Self {
                Self { pool }
            }

            async fn prepare(
                &self,
                owner: Uuid,
                previous: Option<Uuid>,
                blocker: DependencyScope,
                blocked: DependencyScope,
            ) -> DomainResult<Transaction<'static, $db>> {
                let mut tx = self.begin_graph(owner).await?;
                let projects = sqlx::query_scalar::<_, Uuid>(concat!(sql::projects!(), $share))
                    .bind(owner)
                    .bind(blocker.project_id())
                    .bind(blocked.project_id())
                    .bind(previous)
                    .fetch_all(&mut *tx)
                    .await
                    .map_err(write_error)?;
                // Use a fresh snapshot after a possible wait on a hierarchy writer.
                for path in [blocker, blocked] {
                    let project = path.project_id();
                    if !projects.contains(&project) {
                        return Err(DomainError::not_found("Project", project.to_string()));
                    }
                    if let DependencyScope::Work(work) = path {
                        let live = scoped!(sqlx::query_scalar::<_, bool>(TARGET), owner, work)
                            .fetch_one(&mut *tx)
                            .await
                            .map_err(write_error)?;
                        if !live {
                            return Err(DomainError::not_found("Work item", work.item_id.to_string()));
                        }
                    }
                }
                Ok(tx)
            }

            async fn graph(
                tx: &mut Transaction<'_, $db>,
                owner: Uuid,
            ) -> DomainResult<Vec<Dependency>> {
                let rows = sqlx::query_as::<_, DependencyRow>(sql::GRAPH)
                    .bind(owner)
                    .fetch_all(&mut **tx)
                    .await
                    .map_err(write_error)?;
                restore(rows)
            }

            async fn advance(
                tx: &mut Transaction<'_, $db>,
                edit: Edit,
                record: &Record,
            ) -> DomainResult<()> {
                validate_save(edit, record, "dependency")?;
                let changed = sqlx::query(sql::ADVANCE)
                    .bind(edit.owner)
                    .bind(edit.id)
                    .bind(edit.expected_revision)
                    .bind(edit.at.as_microsecond())
                    .bind(record.deleted_at().map(|at| at.as_microsecond()))
                    .execute(&mut **tx)
                    .await
                    .map_err(write_error)?;
                if changed.rows_affected() != 1 {
                    return Err(stale());
                }
                Ok(())
            }
        }

        impl DependencyCascade for Transaction<'_, $db> {
            async fn delete_dependencies(&mut self, edit: Edit, project: Uuid) -> DomainResult<()> {
                let live = sqlx::query_scalar::<_, i64>(concat!(
                    "SELECT COUNT(*) FROM (
                         SELECT r.id FROM records r WHERE r.owner_id = $1 AND r.deleted_at IS NULL
                           AND r.id IN (", sql::incident!(), ")
                         ORDER BY r.id ", $update, ") locked"
                ))
                .bind(edit.owner)
                .bind(edit.id)
                .bind(project)
                .fetch_one(&mut **self)
                .await
                .map_err(write_error)?;
                let changed = sqlx::query(sql::CASCADE)
                    .bind(edit.owner)
                    .bind(edit.id)
                    .bind(project)
                    .bind(edit.at.as_microsecond())
                    .execute(&mut **self)
                    .await
                    .map_err(write_error)?;
                if u64::try_from(live).ok() != Some(changed.rows_affected()) {
                    return Err(stale());
                }
                Ok(())
            }
        }

        #[async_trait]
        impl DependencyRepository for $name {
            async fn create(
                &self,
                owner: Uuid,
                record: Record,
                blocker: DependencyScope,
                blocked: DependencyScope,
            ) -> DomainResult<Dependency> {
                validate_create(owner, &record, "dependency")?;
                let mut tx = self.prepare(owner, None, blocker, blocked).await?;
                sqlx::query(sql::INSERT_RECORD)
                    .bind(owner)
                    .bind(record.id())
                    .bind(record.created_at().as_microsecond())
                    .execute(&mut *tx)
                    .await
                    .map_err(|error| {
                        if error.as_database_error().is_some_and(|err| err.is_unique_violation()) {
                            DomainError::business_rule("The record ID is already in use.", "DUPLICATE_ID")
                        } else {
                            write_error(error)
                        }
                    })?;
                let graph = Self::graph(&mut tx, owner).await?;
                let edge = Dependency::link(record, blocker.target(), blocked.target(), &graph)?;
                fields!(sqlx::query(sql::INSERT), edge)
                    .execute(&mut *tx)
                    .await
                    .map_err(write_error)?;
                tx.commit().await.map_err(write_error)?;
                Ok(edge)
            }

            async fn get(&self, owner: Uuid, id: Uuid) -> DomainResult<Option<Dependency>> {
                let row = sqlx::query_as::<_, DependencyRow>(sql::GET)
                    .bind(owner)
                    .bind(id)
                    .fetch_optional(&self.pool)
                    .await
                    .map_err(|err| DomainError::internal("database.dependencies.get.failed", err))?;
                row.map(Dependency::try_from).transpose()
            }

            async fn list(
                &self,
                owner: Uuid,
                page: PaginationOptions,
            ) -> DomainResult<PaginatedResult<Dependency>> {
                let rows = sqlx::query_as::<_, DependencyRow>(sql::LIST)
                    .bind(owner)
                    .bind(i64::from(page.limit))
                    .bind(i64::from(page.offset));
                let count = sqlx::query_scalar::<_, i64>(sql::COUNT).bind(owner);
                let (rows, total) =
                    tokio::try_join!(rows.fetch_all(&self.pool), count.fetch_one(&self.pool))
                        .map_err(|err| DomainError::internal("database.dependencies.list.failed", err))?;
                Ok(PaginatedResult {
                    items: restore(rows)?,
                    total: u64::try_from(total).map_err(invalid)?,
                })
            }

            async fn schedule_warnings(
                &self,
                owner: Uuid,
                page: PaginationOptions,
            ) -> DomainResult<PaginatedResult<DependencyScheduleWarning>> {
                let failed = |err| DomainError::internal("database.dependencies.schedule.failed", err);
                let mut tx = self.pool.begin_with($read).await.map_err(failed)?;
                let total = sqlx::query_scalar::<_, i64>(sql::WARNINGS_COUNT)
                    .bind(owner)
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(failed)?;
                let rows = sqlx::query_as::<_, ScheduleWarningRow>($warnings)
                    .bind(owner)
                    .bind(i64::from(page.limit))
                    .bind(i64::from(page.offset))
                    .fetch_all(&mut *tx)
                    .await
                    .map_err(failed)?;
                tx.commit().await.map_err(failed)?;
                Ok(PaginatedResult {
                    items: rows.into_iter().map(DependencyScheduleWarning::try_from).collect::<DomainResult<_>>()?,
                    total: u64::try_from(total).map_err(invalid)?,
                })
            }

            async fn project_task_dependencies(
                &self,
                owner: Uuid,
                project: Uuid,
                page: PaginationOptions,
            ) -> DomainResult<PaginatedResult<Dependency>> {
                let failed = |err| DomainError::internal("database.dependencies.project-list.failed", err);
                let mut tx = self.pool.begin_with($read).await.map_err(failed)?;
                let live = sqlx::query_scalar::<_, bool>(sql::LIVE_PROJECT)
                    .bind(owner).bind(project).fetch_one(&mut *tx).await.map_err(failed)?;
                if !live {
                    return Err(DomainError::not_found("Project", project.to_string()));
                }
                let total = sqlx::query_scalar::<_, i64>($project_count)
                    .bind(owner).bind(project).fetch_one(&mut *tx).await.map_err(failed)?;
                let rows = sqlx::query_as::<_, DependencyRow>($project_list)
                    .bind(owner).bind(project)
                    .bind(i64::from(page.limit)).bind(i64::from(page.offset))
                    .fetch_all(&mut *tx).await.map_err(failed)?;
                tx.commit().await.map_err(failed)?;
                Ok(PaginatedResult {
                    items: restore(rows)?,
                    total: u64::try_from(total).map_err(invalid)?,
                })
            }

            async fn update(
                &self,
                edit: Edit,
                blocker: DependencyScope,
                blocked: DependencyScope,
            ) -> DomainResult<Dependency> {
                let mut tx = self.prepare(edit.owner, Some(edit.id), blocker, blocked).await?;
                let mut graph = Self::graph(&mut tx, edit.owner).await?;
                let index = graph.iter().position(|edge| edge.id() == edit.id)
                    .ok_or_else(|| missing(edit.id))?;
                let mut edge = graph.swap_remove(index);
                edge.retarget(edit, blocker.target(), blocked.target(), &graph)?;
                if edge.record().revision() != edit.expected_revision {
                    Self::advance(&mut tx, edit, edge.record()).await?;
                    let changed = fields!(sqlx::query(sql::UPDATE), edge)
                        .execute(&mut *tx)
                        .await
                        .map_err(write_error)?;
                    if changed.rows_affected() != 1 {
                        return Err(stale());
                    }
                }
                tx.commit().await.map_err(write_error)?;
                Ok(edge)
            }

            async fn delete(&self, edit: Edit) -> DomainResult<()> {
                let mut tx = self.pool.begin_write(edit.owner).await.map_err(write_error)?;
                let row = sqlx::query_as::<_, DependencyRow>(sql::GET)
                    .bind(edit.owner)
                    .bind(edit.id)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(write_error)?
                    .ok_or_else(|| missing(edit.id))?;
                let mut edge = Dependency::try_from(row)?;
                edge.delete(edit)?;
                Self::advance(&mut tx, edit, edge.record()).await?;
                tx.commit().await.map_err(write_error)
            }
        }
    };
}

dependency_repository!(
    PgDependencyRepository,
    Postgres,
    "FOR SHARE OF r",
    "FOR UPDATE OF r",
    "BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY",
    sql::WARNINGS_PG,
    sql::PROJECT_TASK_COUNT_PG,
    sql::PROJECT_TASK_LIST_PG
);
dependency_repository!(
    SqliteDependencyRepository,
    Sqlite,
    "",
    "",
    "BEGIN",
    sql::WARNINGS_SQLITE,
    sql::PROJECT_TASK_COUNT_SQLITE,
    sql::PROJECT_TASK_LIST_SQLITE
);
