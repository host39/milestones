use milestones_core::domains::jobs::{Job, JobFailure, retry_seconds};
use milestones_core::{DomainError, DomainResult};
use sqlx::{Connection, PgConnection, PgPool};

#[derive(Clone)]
pub struct PgJobRepository(PgPool);

#[derive(sqlx::FromRow)]
pub struct JobStatus {
    pub name: String,
    pub cadence_seconds: i32,
    pub next_run_at: String,
    pub last_started_at: Option<String>,
    pub last_finished_at: Option<String>,
    pub failures: i32,
    pub last_error: Option<String>,
}

pub struct JobClaim {
    session: PgConnection,
    job: Job,
    generation: i64,
    failures: i32,
}

impl PgJobRepository {
    pub fn new(pool: PgPool) -> Self {
        Self(pool)
    }

    pub async fn register(&self, job: Job) -> sqlx::Result<()> {
        sqlx::query(
            "INSERT INTO scheduled_jobs (name, cadence_seconds) VALUES ($1, $2)
             ON CONFLICT (name) DO NOTHING",
        )
        .bind(job.name())
        .bind(job.cadence_seconds())
        .execute(&self.0)
        .await?;
        Ok(())
    }

    pub async fn claim(&self, job: Job) -> sqlx::Result<Option<JobClaim>> {
        let due = sqlx::query_scalar::<_, bool>(
            "SELECT next_run_at <= now() FROM scheduled_jobs WHERE name = $1",
        )
        .bind(job.name())
        .fetch_one(&self.0)
        .await?;
        if !due {
            return Ok(None);
        }

        // Never return a session lock to the pool, even on cancellation. A dedicated
        // connection also leaves the entire pool available to the handler.
        let mut session = PgConnection::connect_with(&self.0.connect_options()).await?;
        let locked =
            sqlx::query_scalar::<_, bool>("SELECT pg_try_advisory_lock(73935, hashtext($1))")
                .bind(job.name())
                .fetch_one(&mut session)
                .await?;
        if !locked {
            return Ok(None);
        }

        // Recheck after taking the lock. Do not hold a transaction during execution.
        let row = sqlx::query_as::<_, (i64, i32)>(
            "UPDATE scheduled_jobs SET generation = generation + 1,
                    last_started_at = now(), last_finished_at = NULL
             WHERE name = $1 AND next_run_at <= now()
             RETURNING generation, failures",
        )
        .bind(job.name())
        .fetch_optional(&mut session)
        .await?;
        Ok(row.map(|(generation, failures)| JobClaim {
            session,
            job,
            generation,
            failures,
        }))
    }

    pub async fn list(&self) -> DomainResult<Vec<JobStatus>> {
        sqlx::query_as(
            r#"SELECT name, cadence_seconds, failures, last_error,
               to_char(next_run_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.US"Z"') AS next_run_at,
               to_char(last_started_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.US"Z"') AS last_started_at,
               to_char(last_finished_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.US"Z"') AS last_finished_at
               FROM scheduled_jobs ORDER BY name"#,
        )
        .fetch_all(&self.0)
        .await
        .map_err(|err| DomainError::internal("database.jobs.list.failed", err))
    }
}

impl JobClaim {
    /// Consume the lock owner. A stale completion cannot change a newer schedule.
    pub async fn finish(mut self, result: Result<(), JobFailure>) -> sqlx::Result<bool> {
        let error = result.err().map(JobFailure::code);
        let delay = error.map(|_| retry_seconds(self.failures));
        let failures = if error.is_some() {
            self.failures.saturating_add(1)
        } else {
            0
        };
        let update = sqlx::query(
            "UPDATE scheduled_jobs SET last_finished_at = now(),
               next_run_at = now() + coalesce($3, cadence_seconds) * interval '1 second',
               failures = $4, last_error = $5
             WHERE name = $1 AND generation = $2",
        )
        .bind(self.job.name())
        .bind(self.generation)
        .bind(delay)
        .bind(failures)
        .bind(error)
        .execute(&mut self.session)
        .await?;
        Ok(update.rows_affected() == 1)
    }
}
