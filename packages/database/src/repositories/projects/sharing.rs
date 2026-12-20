use milestones_core::{
    DomainError, DomainResult, PaginatedResult, PaginationOptions, Schedule, SharedProject,
};
use sqlx::{Postgres, QueryBuilder, Transaction};
use uuid::Uuid;

use crate::repositories::owner::OwnerWrite;
use crate::repositories::projects::PgProjectRepository;
use crate::repositories::projects::row::parse_status;

const SUMMARY_COLUMNS: &str = "SELECT p.id, p.title, p.short_description, p.status,
    to_char(p.start_date, 'YYYY-MM-DD') AS start_date,
    to_char(p.end_date, 'YYYY-MM-DD') AS end_date";
const LIVE_SHARES: &str = " FROM project_readers s
    JOIN projects p ON p.owner_id = s.owner_id AND p.id = s.project_id
    JOIN records r ON r.owner_id = p.owner_id AND r.id = p.id AND r.kind = 'project'
    WHERE r.deleted_at IS NULL AND NOT p.archived AND s.reader_id = ";

fn shared_query(columns: &'static str, reader: Uuid) -> QueryBuilder<Postgres> {
    let mut query = QueryBuilder::new(columns);
    query.push(LIVE_SHARES).push_bind(reader);
    query
}

#[derive(sqlx::FromRow)]
struct SharedProjectRow {
    id: Uuid,
    title: String,
    short_description: String,
    status: String,
    start_date: Option<String>,
    end_date: Option<String>,
}

impl TryFrom<SharedProjectRow> for SharedProject {
    type Error = DomainError;

    fn try_from(row: SharedProjectRow) -> DomainResult<Self> {
        let date = |input: Option<String>| {
            input
                .map(|value| value.parse())
                .transpose()
                .map_err(|error| {
                    DomainError::internal("database.projects.share.date.invalid", error)
                })
        };
        let schedule =
            Schedule::new(date(row.start_date)?, date(row.end_date)?).map_err(|error| {
                DomainError::internal("database.projects.share.date.invalid", error)
            })?;
        Ok(Self {
            id: row.id,
            title: row.title,
            description: row.short_description,
            status: parse_status(&row.status)?,
            schedule,
        })
    }
}

fn failure(error: sqlx::Error) -> DomainError {
    DomainError::internal("database.projects.share.failed", error)
}

fn missing_project(id: Uuid) -> DomainError {
    DomainError::not_found("Project", id.to_string())
}

impl PgProjectRepository {
    pub(super) async fn share_summary(
        &self,
        reader: Uuid,
        project: Uuid,
    ) -> DomainResult<Option<SharedProject>> {
        shared_query(SUMMARY_COLUMNS, reader)
            .push(" AND p.id = ")
            .push_bind(project)
            .build_query_as::<SharedProjectRow>()
            .fetch_optional(&self.pool)
            .await
            .map_err(failure)?
            .map(SharedProject::try_from)
            .transpose()
    }

    pub(super) async fn list_shares(
        &self,
        reader: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<SharedProject>> {
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await
            .map_err(failure)?;
        let total: i64 = shared_query("SELECT COUNT(*)", reader)
            .build_query_scalar()
            .fetch_one(&mut *tx)
            .await
            .map_err(failure)?;
        let rows = shared_query(SUMMARY_COLUMNS, reader)
            .push(" ORDER BY p.id LIMIT ")
            .push_bind(i64::from(page.limit))
            .push(" OFFSET ")
            .push_bind(i64::from(page.offset))
            .build_query_as::<SharedProjectRow>()
            .fetch_all(&mut *tx)
            .await
            .map_err(failure)?;
        tx.commit().await.map_err(failure)?;
        Ok(PaginatedResult {
            items: rows
                .into_iter()
                .map(SharedProject::try_from)
                .collect::<DomainResult<_>>()?,
            total: u64::try_from(total).map_err(|error| {
                DomainError::internal("database.projects.share.count.invalid", error)
            })?,
        })
    }

    async fn lock_share(
        &self,
        owner: Uuid,
        project: Uuid,
    ) -> DomainResult<Transaction<'static, Postgres>> {
        let mut tx = self.pool.begin_write(owner).await.map_err(failure)?;
        sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM records
             WHERE owner_id = $1 AND id = $2 AND kind = 'project' AND deleted_at IS NULL
             FOR UPDATE",
        )
        .bind(owner)
        .bind(project)
        .fetch_optional(&mut *tx)
        .await
        .map_err(failure)?
        .ok_or_else(|| missing_project(project))?;
        Ok(tx)
    }

    pub(super) async fn grant_reader(
        &self,
        owner: Uuid,
        project: Uuid,
        reader: Uuid,
    ) -> DomainResult<()> {
        let mut tx = self.lock_share(owner, project).await?;
        // Read archive state after acquiring the same record lock as project writes.
        let available = sqlx::query_scalar::<_, bool>(
            "SELECT NOT archived FROM projects WHERE owner_id = $1 AND id = $2",
        )
        .bind(owner)
        .bind(project)
        .fetch_optional(&mut *tx)
        .await
        .map_err(failure)?;
        if available != Some(true) {
            return Err(missing_project(project));
        }

        sqlx::query(
            "INSERT INTO project_readers (owner_id, project_id, reader_id) VALUES ($1, $2, $3)
             ON CONFLICT DO NOTHING",
        )
        .bind(owner)
        .bind(project)
        .bind(reader)
        .execute(&mut *tx)
        .await
        .map_err(|error| {
            if error
                .as_database_error()
                .is_some_and(|error| error.is_foreign_key_violation())
            {
                DomainError::not_found("Account", reader.to_string())
            } else {
                failure(error)
            }
        })?;
        tx.commit().await.map_err(failure)
    }

    pub(super) async fn revoke_reader(
        &self,
        owner: Uuid,
        project: Uuid,
        reader: Uuid,
    ) -> DomainResult<()> {
        let mut tx = self.lock_share(owner, project).await?;
        sqlx::query(
            "DELETE FROM project_readers WHERE owner_id = $1 AND project_id = $2 AND reader_id = $3",
        )
        .bind(owner)
        .bind(project)
        .bind(reader)
        .execute(&mut *tx)
        .await
        .map_err(failure)?;
        tx.commit().await.map_err(failure)
    }
}
