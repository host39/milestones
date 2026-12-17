//! Bound the whole read, including checkout and result consumption. Dropping a
//! stream alone does not stop a database engine that is still sorting its input.
use std::time::Duration;

use milestones_core::{DomainError, DomainResult};
use sqlx::postgres::PgDatabaseError;
use sqlx::{Connection, Database, Postgres, Sqlite, Transaction, pool::PoolConnection};
use tokio::time::{Instant, timeout_at};

use crate::repositories::views::ordering::read_error;

pub(super) const BUDGET: Duration = Duration::from_secs(5);

fn timeout() -> DomainError {
    DomainError::business_rule(
        "The aggregate query timed out. Try a narrower filter.",
        "AGGREGATE_TIMEOUT",
    )
}

pub(super) async fn run<T>(
    until: Instant,
    read: impl Future<Output = DomainResult<T>>,
) -> DomainResult<T> {
    let result = timeout_at(until, read).await.map_err(|_| timeout())?;
    // The SQLite progress handler uses this same deadline. An earlier
    // SQLITE_INTERRUPT is unrelated. Also reject late single-poll results.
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

/// Keep a canceled read's connection out of the pool, including cancellation
/// while installing or removing SQLite's connection-wide callback.
pub(super) struct Read<DB: Database> {
    connection: PoolConnection<DB>,
    clean: bool,
}

impl<DB: Database> Read<DB> {
    pub(super) fn new(connection: PoolConnection<DB>) -> Self {
        Self {
            connection,
            clean: false,
        }
    }
}

impl<DB: Database> Drop for Read<DB> {
    fn drop(&mut self) {
        if !self.clean {
            self.connection.close_on_drop();
        }
    }
}

impl Read<Postgres> {
    pub(super) async fn begin(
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
        sqlx::query(
            "SELECT set_config('statement_timeout', LEAST(NULLIF(setting::int, 0), $1)::text, true)
                     FROM pg_catalog.pg_settings WHERE name = 'statement_timeout'",
        )
        .bind(ms as i32)
        .fetch_one(&mut *tx)
        .await
        .map_err(read_error)?;
        Ok(tx)
    }

    pub(super) async fn reset(&mut self) -> DomainResult<()> {
        // Commit or rollback restores transaction-local settings.
        self.clean = true;
        Ok(())
    }
}

impl Read<Sqlite> {
    pub(super) async fn begin(&mut self, until: Instant) -> DomainResult<Transaction<'_, Sqlite>> {
        self.connection
            .lock_handle()
            .await
            .map_err(read_error)?
            .set_progress_handler(1000, move || Instant::now() < until);
        self.connection.begin().await.map_err(read_error)
    }

    pub(super) async fn reset(&mut self) -> DomainResult<()> {
        self.connection
            .lock_handle()
            .await
            .map_err(read_error)?
            .remove_progress_handler();
        self.clean = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use milestones_core::BoxError;
    use sqlx::PgPool;
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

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
        let mut read = Read::new(pool.acquire().await?);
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
        read.reset().await?;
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

    #[tokio::test]
    async fn sqlite_interrupt_is_scoped_to_the_read() -> Result<(), BoxError> {
        const COUNT: &str = "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL
            SELECT i+1 FROM n WHERE i < 10000) SELECT COUNT(*) FROM n";
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(SqliteConnectOptions::new().in_memory(true))
            .await?;
        sqlx::query("CREATE TEMP TABLE marker (id INTEGER)")
            .execute(&pool)
            .await?;
        let mut read = Read::new(pool.acquire().await?);
        // An independent interrupt has the same code as our VM deadline.
        read.connection
            .lock_handle()
            .await?
            .set_progress_handler(1000, || false);
        let early = run(Instant::now() + BUDGET, async {
            sqlx::query_scalar::<_, i64>(COUNT)
                .fetch_one(&mut *read.connection)
                .await
                .map_err(read_error)
        })
        .await
        .unwrap_err();
        assert_original_cancel(early, "9");
        read.reset().await?;
        drop(read);

        let mut read = Read::new(pool.acquire().await?);
        let until = Instant::now();
        let mut tx = read.begin(until).await?;
        // Exercise the actual handler before passing its result to the timer.
        let interrupt = sqlx::query_scalar::<_, i64>(COUNT)
            .fetch_one(&mut *tx)
            .await
            .unwrap_err();
        assert_eq!(
            interrupt
                .as_database_error()
                .expect("interrupt")
                .code()
                .as_deref(),
            Some("9")
        );
        let error = run(until, async { Err::<(), _>(read_error(interrupt)) })
            .await
            .unwrap_err();
        assert_eq!(error.code(), "AGGREGATE_TIMEOUT");
        drop(tx);
        read.reset().await?;
        drop(read);
        // Same physical connection, no callback left over.
        sqlx::query("SELECT * FROM marker").execute(&pool).await?;
        assert_eq!(
            sqlx::query_scalar::<_, i64>(COUNT).fetch_one(&pool).await?,
            10000
        );

        let mut canceled = Read::new(pool.acquire().await?);
        drop(canceled.begin(Instant::now()).await?);
        drop(canceled);
        // Cancellation before reset must discard the physical connection.
        let markers = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM sqlite_temp_master WHERE name='marker'",
        )
        .fetch_one(&pool)
        .await?;
        assert_eq!(markers, 0);
        assert_eq!(
            sqlx::query_scalar::<_, i64>(COUNT).fetch_one(&pool).await?,
            10000
        );
        Ok(())
    }
}
