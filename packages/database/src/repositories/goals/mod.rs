//! Goal writes reserve IDs and advance revisions in the same transaction as their fields.
//! Project writers lock the old and new live goals in ID order with FOR SHARE,
//! which conflicts with the goal tombstone's NO KEY UPDATE lock.

mod row;

use async_trait::async_trait;
use jiff::Timestamp;
use milestones_core::{
    Activity, DomainError, DomainResult, Edit, Goal, GoalFilter, GoalRepository, PaginatedResult,
    PaginationOptions,
};
use sqlx::{PgPool, Postgres, QueryBuilder};
use uuid::Uuid;

use crate::repositories::activity::{ActivityReader, activity_error};
use crate::repositories::attachments::AttachmentCascade;
use crate::repositories::filter::{clauses, names};
use crate::repositories::goals::row::GoalRow;
use crate::repositories::owner::OwnerWrite;
use crate::repositories::read::snapshot;
use crate::repositories::record::{color, stale, validate_create, validate_save};
use crate::repositories::search::SearchWriter;
use crate::repositories::sharing::end_sharing;
use crate::repositories::undo::check_creation;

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

const CREATED: &str = "INSERT INTO record_activity
    (record_id, owner_id, kind, user_id, revision, occurred_at, title, description, icon, color, sort_order, deleted)
    VALUES ($1, $2, 'goal', $2, 1, $3, TRUE, TRUE, TRUE, TRUE, TRUE, FALSE)";

// The successful header CAS locks this revision. Compare normalized values against
// the previous fields before replacing them, including transitions to or from NULL.
const CHANGED: &str = "INSERT INTO record_activity
    (record_id, owner_id, kind, user_id, revision, occurred_at, title, description, icon, color, sort_order, deleted)
    SELECT id, owner_id, kind, $2, $8, $9, title IS DISTINCT FROM $3, description IS DISTINCT FROM $4,
           icon IS DISTINCT FROM $5, color IS DISTINCT FROM $6, sort_order IS DISTINCT FROM $7, $10
    FROM goals WHERE id = $1 AND owner_id = $2";
// The goal lock excludes new links. The matching project records have just been
// advanced under this transaction and still carry their old goal link.
const DETACHED: &str = "INSERT INTO record_activity
    (owner_id, record_id, kind, user_id, revision, occurred_at, goal_link)
    SELECT r.owner_id, r.id, r.kind, $1, r.revision, r.updated_at, TRUE
    FROM records r JOIN projects p USING (owner_id, id, kind)
    WHERE r.owner_id = $1 AND p.goal_id = $2 AND r.deleted_at IS NULL AND r.updated_at = $3";

// A project changed after the deletion time, or at the revision limit, must make the
// whole write fail. Compare rows updated and detached before committing either one.
const ADVANCE_PROJECTS: &str = "UPDATE records SET revision = revision + 1, updated_at = $1
    WHERE owner_id = $2 AND kind = 'project' AND deleted_at IS NULL
      AND updated_at <= $1 AND revision < 9223372036854775807
      AND id IN (SELECT id FROM projects WHERE owner_id = $2 AND goal_id = $3)";
const DETACH_PROJECTS: &str = "UPDATE projects SET goal_id = NULL
    WHERE owner_id = $1 AND goal_id = $2
      AND id IN (SELECT id FROM records WHERE owner_id = $1 AND kind = 'project' AND deleted_at IS NULL)";

macro_rules! columns {
    () => {
        "SELECT r.id, r.owner_id, r.created_at, r.updated_at, r.revision,
                g.title, g.description, g.icon, g.color, g.sort_order"
    };
}

macro_rules! live_goals {
    () => {
        " FROM records r JOIN goals g USING (owner_id, id, kind)
          WHERE r.deleted_at IS NULL AND r.owner_id = "
    };
}

const GET: &str = concat!(columns!(), live_goals!(), "$1 AND r.id = $2");

fn list_query(select: &'static str, owner: Uuid, filter: &GoalFilter) -> QueryBuilder<Postgres> {
    let mut query = QueryBuilder::new(select);
    query.push(live_goals!()).push_bind(owner);
    clauses(&mut query, filter.clauses(), |query, values| {
        names(query, "g.title", values)
    });
    query
}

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

macro_rules! bind_goal {
    ($query:expr, $owner:expr, $goal:ident) => {{
        let fields = $goal.presentation();
        $query
            .bind($goal.id())
            .bind($owner)
            .bind($goal.title())
            .bind(&fields.description)
            .bind(&fields.icon)
            .bind(color(fields))
            .bind(i64::from($goal.order()))
    }};
}

#[derive(Clone, Debug)]
pub struct PgGoalRepository {
    pool: PgPool,
}

impl PgGoalRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl GoalRepository for PgGoalRepository {
    async fn create(&self, owner: Uuid, goal: &Goal) -> DomainResult<()> {
        validate_create(owner, goal.record(), "goal")?;
        let mut transaction = self.pool.begin_write(owner).await?;
        sqlx::query(INSERT_RECORD)
            .bind(goal.id())
            .bind(owner)
            .bind(goal.record().created_at().as_microsecond())
            .execute(&mut *transaction)
            .await
            .map_err(write_error)?;
        bind_goal!(sqlx::query(INSERT_GOAL), owner, goal)
            .execute(&mut *transaction)
            .await
            .map_err(write_error)?;
        sqlx::query(CREATED)
            .bind(goal.id())
            .bind(owner)
            .bind(goal.record().created_at().as_microsecond())
            .execute(&mut *transaction)
            .await
            .map_err(activity_error)?;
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

    async fn activity(
        &self,
        owner: Uuid,
        id: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Activity>> {
        self.pool.history(owner, id, "goal", None, page).await
    }

    async fn list(
        &self,
        owner: Uuid,
        filter: &GoalFilter,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Goal>> {
        let failed = |err| DomainError::internal("database.goals.list.failed", err);
        snapshot(&self.pool, async move |mut tx| {
            let total: i64 = list_query("SELECT COUNT(*)", owner, filter)
                .build_query_scalar()
                .fetch_one(&mut *tx)
                .await
                .map_err(failed)?;
            let rows = list_query(columns!(), owner, filter)
                .push(" ORDER BY g.sort_order, g.id LIMIT ")
                .push_bind(i64::from(page.limit))
                .push(" OFFSET ")
                .push_bind(i64::from(page.offset))
                .build_query_as::<GoalRow>()
                .fetch_all(&mut *tx)
                .await
                .map_err(failed)?;
            tx.commit().await.map_err(failed)?;
            Ok(PaginatedResult {
                items: rows
                    .into_iter()
                    .map(Goal::try_from)
                    .collect::<DomainResult<_>>()?,
                total: u64::try_from(total)
                    .map_err(|err| DomainError::internal("database.goals.count.invalid", err))?,
            })
        })
        .await
    }

    async fn save_checked(
        &self,
        edit: Edit,
        goal: &Goal,
        unchanged_since: Option<Timestamp>,
    ) -> DomainResult<()> {
        let record = goal.record();
        validate_save(edit, record, "goal")?;
        let mut transaction = if unchanged_since.is_some() {
            self.pool.begin_exclusive_write(edit.owner).await?
        } else {
            self.pool.begin_write(edit.owner).await?
        };
        if let Some(since) = unchanged_since {
            check_creation(&mut transaction, edit, "goal", since).await?;
        }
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
        let updated = bind_goal!(sqlx::query(CHANGED), edit.owner, goal)
            .bind(record.revision())
            .bind(edit.at.as_microsecond())
            .bind(record.is_deleted())
            .execute(&mut *transaction)
            .await
            .map_err(activity_error)?;
        if updated.rows_affected() != 1 {
            return Err(stale());
        }
        let updated = bind_goal!(sqlx::query(UPDATE_GOAL), edit.owner, goal)
            .execute(&mut *transaction)
            .await
            .map_err(write_error)?;
        if updated.rows_affected() != 1 {
            return Err(stale());
        }
        if record.is_deleted() {
            end_sharing(&mut transaction, edit.owner, edit.id).await?;
            transaction.delete_attachments(edit, edit.id, None).await?;
            let advanced = sqlx::query(ADVANCE_PROJECTS)
                .bind(edit.at.as_microsecond())
                .bind(edit.owner)
                .bind(edit.id)
                .execute(&mut *transaction)
                .await
                .map_err(write_error)?;
            let entries = sqlx::query(DETACHED)
                .bind(edit.owner)
                .bind(edit.id)
                .bind(edit.at.as_microsecond())
                .execute(&mut *transaction)
                .await
                .map_err(activity_error)?;
            if entries.rows_affected() != advanced.rows_affected() {
                return Err(stale());
            }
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
