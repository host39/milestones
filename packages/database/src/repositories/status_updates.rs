use async_trait::async_trait;
use jiff::Timestamp;
use jiff::civil::Date;
use milestones_core::{
    DomainError, DomainResult, PaginatedResult, PaginationOptions, Schedule, Shared, StatusUpdate,
    StatusUpdateFields, StatusUpdateRepository,
};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::repositories::owner::OwnerWrite;

macro_rules! columns {
    () => {
        "u.id, u.kind, u.record_id, u.author_id, u.state, u.note, u.start_date::text,
         u.target_date::text, u.created_at, u.edited_at"
    };
}

const LIST: &str = concat!(
    "SELECT ",
    columns!(),
    " FROM status_updates u WHERE u.owner_id = $1 AND u.record_id = $2
      ORDER BY u.created_at DESC, u.id DESC LIMIT $3 OFFSET $4"
);

const LATEST: &str = concat!(
    "SELECT DISTINCT ON (u.record_id) ",
    columns!(),
    " FROM status_updates u
      JOIN records r ON r.owner_id = u.owner_id AND r.id = u.record_id AND r.deleted_at IS NULL
      WHERE u.record_id IN (
        SELECT project_id FROM project_access WHERE account_id = $1
        UNION SELECT id FROM goals WHERE owner_id = $1
        UNION SELECT record_id FROM members WHERE account_id = $1 AND accepted_at IS NOT NULL)
      ORDER BY u.record_id, u.created_at DESC, u.id DESC"
);

const ADD: &str = "INSERT INTO status_updates
       (id, owner_id, record_id, kind, author_id, state, note, start_date, target_date, created_at)
     SELECT $1, owner_id, id, kind, $5, $6, $7, $8::date, $9::date, $10 FROM records
     WHERE owner_id = $2 AND id = $3 AND kind = $4 AND deleted_at IS NULL";

const CHANGE: &str = "UPDATE status_updates SET state = $4, note = $5, start_date = $6::date,
       target_date = $7::date, edited_at = $8
     WHERE owner_id = $1 AND record_id = $2 AND id = $3";

fn failed(error: sqlx::Error) -> DomainError {
    DomainError::internal("database.status-updates.failed", error)
}

fn invalid(error: impl Into<milestones_core::BoxError>) -> DomainError {
    DomainError::internal("database.status-updates.invalid", error)
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    kind: String,
    record_id: Uuid,
    author_id: Uuid,
    state: String,
    note: String,
    start_date: Option<String>,
    target_date: Option<String>,
    created_at: i64,
    edited_at: Option<i64>,
}

fn date(value: Option<String>) -> DomainResult<Option<Date>> {
    value
        .map(|value| value.parse().map_err(invalid))
        .transpose()
}

impl TryFrom<Row> for StatusUpdate {
    type Error = DomainError;

    fn try_from(row: Row) -> DomainResult<Self> {
        Ok(Self {
            id: row.id,
            target: match row.kind.as_str() {
                "goal" => Shared::Goal(row.record_id),
                _ => Shared::Project(row.record_id),
            },
            author: row.author_id,
            fields: StatusUpdateFields {
                state: row.state.parse().map_err(|error: String| invalid(error))?,
                note: row.note,
                schedule: Schedule::new(date(row.start_date)?, date(row.target_date)?)?,
            },
            created_at: Timestamp::from_microsecond(row.created_at).map_err(invalid)?,
            edited_at: row
                .edited_at
                .map(Timestamp::from_microsecond)
                .transpose()
                .map_err(invalid)?,
        })
    }
}

/// Everyone in the goal or project follows its owner's cursor.
async fn publish(mut tx: Transaction<'_, Postgres>, owner: Uuid) -> DomainResult<()> {
    sqlx::query(
        "INSERT INTO owner_changes (owner_id, revision) VALUES ($1, 1)
         ON CONFLICT (owner_id) DO UPDATE SET revision = owner_changes.revision + 1",
    )
    .bind(owner)
    .execute(&mut *tx)
    .await
    .map_err(failed)?;
    tx.commit().await.map_err(failed)
}

#[derive(Clone, Debug)]
pub struct PgStatusUpdateRepository {
    pool: PgPool,
}

impl PgStatusUpdateRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl StatusUpdateRepository for PgStatusUpdateRepository {
    async fn list(
        &self,
        owner: Uuid,
        target: Shared,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<StatusUpdate>> {
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await
            .map_err(failed)?;
        let total = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM status_updates WHERE owner_id = $1 AND record_id = $2",
        )
        .bind(owner)
        .bind(target.id())
        .fetch_one(&mut *tx)
        .await
        .map_err(failed)?;
        let rows = sqlx::query_as::<_, Row>(LIST)
            .bind(owner)
            .bind(target.id())
            .bind(i64::from(page.limit))
            .bind(i64::from(page.offset))
            .fetch_all(&mut *tx)
            .await
            .map_err(failed)?;
        tx.commit().await.map_err(failed)?;
        Ok(PaginatedResult {
            items: rows
                .into_iter()
                .map(StatusUpdate::try_from)
                .collect::<DomainResult<_>>()?,
            total: u64::try_from(total).map_err(invalid)?,
        })
    }

    async fn latest(&self, account: Uuid) -> DomainResult<Vec<StatusUpdate>> {
        sqlx::query_as::<_, Row>(LATEST)
            .bind(account)
            .fetch_all(&self.pool)
            .await
            .map_err(failed)?
            .into_iter()
            .map(StatusUpdate::try_from)
            .collect()
    }

    async fn author(&self, owner: Uuid, target: Shared, id: Uuid) -> DomainResult<Option<Uuid>> {
        sqlx::query_scalar(
            "SELECT author_id FROM status_updates WHERE owner_id = $1 AND record_id = $2 AND id = $3",
        )
        .bind(owner)
        .bind(target.id())
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(failed)
    }

    async fn add(&self, owner: Uuid, update: &StatusUpdate) -> DomainResult<bool> {
        let StatusUpdateFields {
            state,
            note,
            schedule,
        } = &update.fields;
        let mut tx = self.pool.begin_write(owner).await.map_err(failed)?;
        let result = sqlx::query(ADD)
            .bind(update.id)
            .bind(owner)
            .bind(update.target.id())
            .bind(update.target.kind())
            .bind(update.author)
            .bind(state.as_str())
            .bind(note)
            .bind(schedule.start().map(|date| date.to_string()))
            .bind(schedule.end().map(|date| date.to_string()))
            .bind(update.created_at.as_microsecond())
            .execute(&mut *tx)
            .await
            .map_err(failed)?;
        publish(tx, owner).await?;
        Ok(result.rows_affected() == 1)
    }

    async fn change(
        &self,
        owner: Uuid,
        target: Shared,
        id: Uuid,
        fields: &StatusUpdateFields,
        at: Timestamp,
    ) -> DomainResult<bool> {
        let mut tx = self.pool.begin_write(owner).await.map_err(failed)?;
        let result = sqlx::query(CHANGE)
            .bind(owner)
            .bind(target.id())
            .bind(id)
            .bind(fields.state.as_str())
            .bind(&fields.note)
            .bind(fields.schedule.start().map(|date| date.to_string()))
            .bind(fields.schedule.end().map(|date| date.to_string()))
            .bind(at.as_microsecond())
            .execute(&mut *tx)
            .await
            .map_err(failed)?;
        publish(tx, owner).await?;
        Ok(result.rows_affected() == 1)
    }

    async fn delete(&self, owner: Uuid, target: Shared, id: Uuid) -> DomainResult<bool> {
        let mut tx = self.pool.begin_write(owner).await.map_err(failed)?;
        let result = sqlx::query(
            "DELETE FROM status_updates WHERE owner_id = $1 AND record_id = $2 AND id = $3",
        )
        .bind(owner)
        .bind(target.id())
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(failed)?;
        publish(tx, owner).await?;
        Ok(result.rows_affected() == 1)
    }
}
