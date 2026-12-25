//! Bound the whole read, including checkout and result consumption. Dropping a
//! stream alone does not stop a database engine that is still sorting its input.
use std::time::Duration;

use milestones_core::{DomainError, DomainResult};
use sqlx::postgres::PgDatabaseError;
use sqlx::{Connection, PgPool, Postgres, Transaction, pool::PoolConnection};
use tokio::time::{Instant, timeout_at};
use uuid::Uuid;

fn read_error(error: sqlx::Error) -> DomainError {
    DomainError::internal("database.planning.read.failed", error)
}

pub(crate) const BUDGET: Duration = Duration::from_secs(5);

fn timeout() -> DomainError {
    DomainError::business_rule(
        "The aggregate query timed out. Try a narrower filter.",
        "AGGREGATE_TIMEOUT",
    )
}

pub(crate) async fn run<T>(
    until: Instant,
    read: impl Future<Output = DomainResult<T>>,
) -> DomainResult<T> {
    bounded(until, timeout, read).await
}

async fn bounded<T>(
    until: Instant,
    timeout: fn() -> DomainError,
    read: impl Future<Output = DomainResult<T>>,
) -> DomainResult<T> {
    let result = timeout_at(until, read).await.map_err(|_| timeout())?;
    // Reject late single-poll results.
    if Instant::now() >= until {
        return Err(timeout());
    }
    // A stricter PostgreSQL statement_timeout may fire first. SQLSTATE
    // 57014 alone also covers user cancellation. Fail closed on ambiguous
    // diagnostics (including localized messages) before our own deadline.
    if let Err(DomainError::Internal {
        source: Some(source),
        ..
    }) = &result
        && let Some(sqlx::Error::Database(error)) = source.downcast_ref::<sqlx::Error>()
        && let Some(pg) = error.try_downcast_ref::<PgDatabaseError>()
        && pg.code() == "57014"
        && pg.message() == "canceling statement due to statement timeout"
    {
        return Err(timeout());
    }
    result
}

/// Cap the entire planning snapshot, not each query independently. Imports, exports and
/// encryption conversion use their own transactions and do not inherit this limit.
pub(crate) async fn snapshot<T>(
    pool: &PgPool,
    work: impl AsyncFnOnce(Transaction<'_, Postgres>) -> DomainResult<T>,
) -> DomainResult<T> {
    let until = Instant::now() + Duration::from_secs(25);
    bounded(
        until,
        || DomainError::business_rule("The request took too long", "REQUEST_TIMEOUT"),
        async {
            let mut read = Read::new(pool, pool.acquire().await.map_err(read_error)?);
            let tx = read.begin(until).await?;
            let result = work(tx).await;
            read.reset();
            result
        },
    )
    .await
}

/// Keep a canceled read's connection out of the pool while the server may still be busy.
pub(crate) struct Read {
    pool: PgPool,
    marker: String,
    pid: Option<i32>,
    connection: PoolConnection<Postgres>,
    clean: bool,
}

impl Read {
    pub(crate) fn new(pool: &PgPool, connection: PoolConnection<Postgres>) -> Self {
        Self {
            pool: pool.clone(),
            marker: format!("milestones-read-{}", Uuid::now_v7()),
            pid: None,
            connection,
            clean: false,
        }
    }

    pub(crate) async fn begin(
        &mut self,
        until: Instant,
    ) -> DomainResult<Transaction<'_, Postgres>> {
        let mut tx = self
            .connection
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await
            .map_err(read_error)?;
        // pg_settings stores statement_timeout in milliseconds. Keep any
        // stricter session policy. Zero means unlimited, never a zero budget.
        let ms = until
            .saturating_duration_since(Instant::now())
            .as_millis()
            .max(1);
        self.pid = Some(
            sqlx::query_scalar(
                "SELECT pg_backend_pid(), set_config('application_name', $2, true),
                    set_config('statement_timeout', LEAST(NULLIF(setting::int, 0), $1)::text, true)
                     FROM pg_catalog.pg_settings WHERE name = 'statement_timeout'",
            )
            .bind(ms as i32)
            .bind(&self.marker)
            .fetch_one(&mut *tx)
            .await
            .map_err(read_error)?,
        );
        Ok(tx)
    }

    pub(crate) fn reset(&mut self) {
        // Commit or rollback restores transaction-local settings.
        self.clean = true;
    }
}

impl Drop for Read {
    fn drop(&mut self) {
        if self.clean {
            return;
        }
        self.connection.close_on_drop();
        let (Some(pid), Ok(runtime)) = (self.pid, tokio::runtime::Handle::try_current()) else {
            return;
        };
        // A dropped socket does not interrupt a sort or lock wait. A transaction-local
        // marker prevents late cleanup from targeting another request after PID reuse.
        let pool = self.pool.clone();
        let marker = self.marker.clone();
        runtime.spawn(async move {
            let cancel = sqlx::query(
                "SELECT pg_cancel_backend(pid) FROM pg_stat_activity
                 WHERE pid=$1 AND application_name=$2 AND datname=current_database()
                   AND usename=current_user AND state='active'",
            )
            .bind(pid)
            .bind(marker)
            .execute(&pool);
            // The original statement_timeout remains the backstop during an outage.
            let _ = tokio::time::timeout(Duration::from_secs(1), cancel).await;
        });
    }
}

#[cfg(test)]
mod tests {
    use milestones_core::BoxError;
    use sqlx::PgPool;

    use super::*;

    #[tokio::test]
    async fn expired_read_never_returns_a_ready_result() {
        let error = run(Instant::now(), async { Ok(42) }).await.unwrap_err();
        assert_eq!(error.code(), "AGGREGATE_TIMEOUT");
    }

    #[sqlx::test(migrations = false)]
    #[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
    async fn postgres_cancels_a_blocked_statement_and_restores_timeout(
        pool: PgPool,
    ) -> Result<(), BoxError> {
        const LOCK: &str = "SELECT pg_advisory_xact_lock(731901)";
        let mut blocker = pool.begin().await?;
        sqlx::query(LOCK).execute(&mut *blocker).await?;
        let mut read = Read::new(&pool, pool.acquire().await?);
        let before: String = sqlx::query_scalar("SHOW statement_timeout")
            .fetch_one(&mut *read.connection)
            .await?;
        // A spent budget selects the shortest nonzero server timeout.
        let mut tx = read.begin(Instant::now()).await?;
        let error = timeout_at(Instant::now() + BUDGET, sqlx::query(LOCK).execute(&mut *tx))
            .await?
            .unwrap_err();
        let failure = run(Instant::now() + BUDGET, async {
            Err::<(), _>(read_error(error))
        })
        .await
        .unwrap_err();
        assert_eq!(failure.code(), "AGGREGATE_TIMEOUT");
        drop(tx);
        read.reset();
        let after: String = sqlx::query_scalar("SHOW statement_timeout")
            .fetch_one(&mut *read.connection)
            .await?;
        assert_eq!(after, before);
        blocker.rollback().await?;
        Ok(())
    }

    #[sqlx::test(migrations = false)]
    #[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
    async fn early_postgres_cancellation_keeps_the_original_error(pool: PgPool) {
        let error = run(Instant::now() + BUDGET, async {
            sqlx::query(
                "DO $$ BEGIN RAISE EXCEPTION USING ERRCODE = '57014',
                MESSAGE = 'canceling statement due to user request'; END; $$",
            )
            .execute(&pool)
            .await
            .map_err(read_error)
        })
        .await
        .unwrap_err();
        assert_original_cancel(error, "57014");
    }

    fn assert_original_cancel(error: DomainError, code: &str) {
        let DomainError::Internal {
            source: Some(source),
            ..
        } = error
        else {
            panic!("expected original database error")
        };
        let db = source
            .downcast_ref::<sqlx::Error>()
            .and_then(sqlx::Error::as_database_error)
            .expect("database error");
        assert_eq!(db.code().as_deref(), Some(code));
    }
}
