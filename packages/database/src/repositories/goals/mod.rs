//! Goal writes reserve IDs and advance revisions in the same transaction as their fields.
//! A future project writer must first lock both old and new live parent records in ID order.
//! On PostgreSQL use FOR SHARE on records, which conflicts with the deletion UPDATE's
//! NO KEY UPDATE lock. FOR KEY SHARE is insufficient. On SQLite acquire the write lock
//! before testing the parent. Hold those locks until the project write commits.

mod row;

use async_trait::async_trait;
use milestones_core::{
    DomainError, DomainResult, Edit, Goal, GoalRepository, PaginatedResult, PaginationOptions,
};
use sqlx::{PgPool, SqlitePool};
use uuid::Uuid;

use crate::repositories::goals::row::GoalRow;
use crate::repositories::record::{color, stale, validate_create, validate_save};
use crate::repositories::search::SearchWriter;

const INSERT_RECORD: &str = "INSERT INTO records (id, owner_id, kind, created_at, updated_at)
    VALUES ($1, $2, 'goal', $3, $3)";
const INSERT_GOAL: &str =
    "INSERT INTO goals (id, owner_id, title, description, icon, color, sort_order)
    VALUES ($1, $2, $3, $4, $5, $6, $7)";
const UPDATE_RECORD: &str =
    "UPDATE records SET revision = revision + 1, updated_at = $1, deleted_at = $2
    WHERE owner_id = $3 AND id = $4 AND kind = 'goal' AND deleted_at IS NULL
      AND revision = $5 AND created_at = $6 AND updated_at <= $1";
const UPDATE_GOAL: &str =
    "UPDATE goals SET title = $3, description = $4, icon = $5, color = $6, sort_order = $7
    WHERE id = $1 AND owner_id = $2";

// A project changed after the deletion time, or at the revision limit, must make the
// whole write fail. Compare rows updated and detached before committing either one.
const ADVANCE_PROJECTS: &str = "UPDATE records SET revision = revision + 1, updated_at = $1
    WHERE owner_id = $2 AND kind = 'project' AND deleted_at IS NULL
      AND updated_at <= $1 AND revision < 9223372036854775807
      AND id IN (SELECT id FROM projects WHERE owner_id = $2 AND goal_id = $3)";
const DETACH_PROJECTS: &str = "UPDATE projects SET goal_id = NULL
    WHERE owner_id = $1 AND goal_id = $2
      AND id IN (SELECT id FROM records WHERE owner_id = $1 AND kind = 'project' AND deleted_at IS NULL)";

macro_rules! select_goals {
    ($suffix:literal) => {
        concat!(
            "SELECT r.id, r.owner_id, r.created_at, r.updated_at, r.revision,
                    g.title, g.description, g.icon, g.color, g.sort_order
             FROM records r JOIN goals g USING (owner_id, id, kind)
             WHERE r.owner_id = $1 AND r.deleted_at IS NULL ",
            $suffix
        )
    };
}

const GET: &str = select_goals!("AND r.id = $2");
const LIST: &str = select_goals!("ORDER BY g.sort_order, g.id LIMIT $2 OFFSET $3");
const COUNT: &str = "SELECT COUNT(*) FROM records r JOIN goals g USING (owner_id, id, kind)
    WHERE r.owner_id = $1 AND r.deleted_at IS NULL";

fn write_error(error: sqlx::Error) -> DomainError {
    if error
        .as_database_error()
        .is_some_and(|err| err.is_unique_violation())
    {
        DomainError::business_rule("The record ID is already in use.", "DUPLICATE_ID")
    } else {
        DomainError::internal("database.goals.write.failed", error)
    }
}

// Both drivers accept numbered $N parameters. Compile these queries once per concrete
// pool so UUIDs bind as native PostgreSQL UUIDs or SQLite blobs without driver erasure.
macro_rules! goal_repository {
    ($name:ident, $pool:ty, $begin:literal) => {
        #[derive(Clone, Debug)]
        pub struct $name {
            pool: $pool,
        }

        impl $name {
            pub fn new(pool: $pool) -> Self {
                Self { pool }
            }
        }

        #[async_trait]
        impl GoalRepository for $name {
            async fn create(&self, owner: Uuid, goal: &Goal) -> DomainResult<()> {
                validate_create(owner, goal.record(), "goal")?;
                let mut transaction = self.pool.begin_with($begin).await.map_err(write_error)?;
                sqlx::query(INSERT_RECORD)
                    .bind(goal.id())
                    .bind(owner)
                    .bind(goal.record().created_at().as_microsecond())
                    .execute(&mut *transaction)
                    .await
                    .map_err(write_error)?;
                let fields = goal.presentation();
                sqlx::query(INSERT_GOAL)
                    .bind(goal.id())
                    .bind(owner)
                    .bind(goal.title())
                    .bind(&fields.description)
                    .bind(&fields.icon)
                    .bind(color(fields))
                    .bind(i64::from(goal.order()))
                    .execute(&mut *transaction)
                    .await
                    .map_err(write_error)?;
                transaction.index_goal(goal).await?;
                transaction.commit().await.map_err(write_error)
            }

            async fn get(&self, owner: Uuid, id: Uuid) -> DomainResult<Option<Goal>> {
                let row = sqlx::query_as::<_, GoalRow>(GET)
                    .bind(owner)
                    .bind(id)
                    .fetch_optional(&self.pool)
                    .await
                    .map_err(|err| DomainError::internal("database.goals.get.failed", err))?;
                row.map(Goal::try_from).transpose()
            }

            async fn list(
                &self,
                owner: Uuid,
                page: PaginationOptions,
            ) -> DomainResult<PaginatedResult<Goal>> {
                let rows = sqlx::query_as::<_, GoalRow>(LIST)
                    .bind(owner)
                    .bind(i64::from(page.limit))
                    .bind(i64::from(page.offset));
                let count = sqlx::query_scalar::<_, i64>(COUNT).bind(owner);
                let (rows, total) =
                    tokio::try_join!(rows.fetch_all(&self.pool), count.fetch_one(&self.pool))
                        .map_err(|err| DomainError::internal("database.goals.list.failed", err))?;
                Ok(PaginatedResult {
                    items: rows
                        .into_iter()
                        .map(Goal::try_from)
                        .collect::<DomainResult<_>>()?,
                    total: u64::try_from(total).map_err(|err| {
                        DomainError::internal("database.goals.count.invalid", err)
                    })?,
                })
            }

            async fn save(&self, edit: Edit, goal: &Goal) -> DomainResult<()> {
                let record = goal.record();
                validate_save(edit, record, "goal")?;
                let mut transaction = self.pool.begin_with($begin).await.map_err(write_error)?;
                let updated = sqlx::query(UPDATE_RECORD)
                    .bind(edit.at.as_microsecond())
                    .bind(record.deleted_at().map(|at| at.as_microsecond()))
                    .bind(edit.owner)
                    .bind(edit.id)
                    .bind(edit.expected_revision)
                    .bind(record.created_at().as_microsecond())
                    .execute(&mut *transaction)
                    .await
                    .map_err(write_error)?;
                if updated.rows_affected() != 1 {
                    return Err(stale());
                }
                let fields = goal.presentation();
                let updated = sqlx::query(UPDATE_GOAL)
                    .bind(goal.id())
                    .bind(edit.owner)
                    .bind(goal.title())
                    .bind(&fields.description)
                    .bind(&fields.icon)
                    .bind(color(fields))
                    .bind(i64::from(goal.order()))
                    .execute(&mut *transaction)
                    .await
                    .map_err(write_error)?;
                if updated.rows_affected() != 1 {
                    return Err(stale());
                }
                if record.is_deleted() {
                    let advanced = sqlx::query(ADVANCE_PROJECTS)
                        .bind(edit.at.as_microsecond())
                        .bind(edit.owner)
                        .bind(edit.id)
                        .execute(&mut *transaction)
                        .await
                        .map_err(write_error)?;
                    let detached = sqlx::query(DETACH_PROJECTS)
                        .bind(edit.owner)
                        .bind(edit.id)
                        .execute(&mut *transaction)
                        .await
                        .map_err(write_error)?;
                    if advanced.rows_affected() != detached.rows_affected() {
                        return Err(stale());
                    }
                }
                transaction.index_goal(goal).await?;
                transaction.commit().await.map_err(write_error)
            }
        }
    };
}

goal_repository!(PgGoalRepository, PgPool, "BEGIN");
goal_repository!(SqliteGoalRepository, SqlitePool, "BEGIN IMMEDIATE");
