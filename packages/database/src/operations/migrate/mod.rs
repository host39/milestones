//! PostgreSQL schema migrations shared by startup and the manual commands.

mod command;
pub mod seed;

use milestones_core::BoxError;
use sqlx::migrate::Migrator;

pub use crate::operations::migrate::command::execute;
use crate::types::DbPool;

pub static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

/// The provider schema goes first; RSAuth checks it again when the provider is built.
pub async fn prepare(pool: &DbPool, auto_migrate: bool) -> Result<(), BoxError> {
    if auto_migrate {
        rsauth::migrate(pool).await?;
    }
    reconcile(pool, &MIGRATOR, auto_migrate).await?;
    tracing::info!(auto_migrate, "database.migrations.ready");
    Ok(())
}

async fn reconcile(pool: &DbPool, migrator: &Migrator, auto_migrate: bool) -> Result<(), BoxError> {
    if auto_migrate {
        // SQLx takes a PostgreSQL advisory lock and validates previous checksums.
        migrator.run(pool).await?;
        return Ok(());
    }

    // Manual mode must work with SELECT alone, even on the history table.
    let applied = sqlx::query_as::<_, (i64, Vec<u8>, bool)>(
        "SELECT version, checksum, success FROM _sqlx_migrations ORDER BY version",
    )
    .fetch_all(pool)
    .await?;
    let expected = migrator
        .iter()
        .filter(|migration| migration.migration_type.is_up_migration())
        .map(|migration| (migration.version, migration.checksum.as_ref(), true));

    if !expected.eq(applied
        .iter()
        .map(|(version, checksum, success)| (*version, checksum.as_slice(), *success)))
    {
        return Err("database.migrations.out-of-date".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use sqlx::SqlSafeStr;
    use sqlx::migrate::{Migration, MigrationType};

    use crate::config::{connect_options, pool_options};
    use crate::{DbConfig, Env};

    #[tokio::test]
    #[ignore = "requires Postgres; see the local checks in CLAUDE.md"]
    async fn startup_migration_modes() -> Result<(), BoxError> {
        let config = DbConfig::parse(&Env::load())?;
        // Keep both migration history and the fixture private to a single session.
        let pool = pool_options(&config)
            .max_connections(1)
            .connect_with(connect_options(&config).options([("search_path", "pg_temp")]))
            .await?;
        let migration = |kind, sql: &'static str| {
            Migration::new(1, "fixture".into(), kind, sql.into_sql_str(), false)
        };
        let migrator = Migrator::with_migrations(vec![
            migration(MigrationType::ReversibleUp, "CREATE TABLE fixture (id int)"),
            migration(MigrationType::ReversibleDown, "DROP TABLE fixture"),
        ]);

        assert!(reconcile(&pool, &migrator, false).await.is_err());
        let missing: bool = sqlx::query_scalar("SELECT to_regclass('_sqlx_migrations') IS NULL")
            .fetch_one(&pool)
            .await?;
        assert!(missing);

        reconcile(&pool, &migrator, true).await?;
        reconcile(&pool, &migrator, true).await?;
        reconcile(&pool, &migrator, false).await?;
        sqlx::query("SELECT id FROM fixture").execute(&pool).await?;

        for change in [
            "UPDATE _sqlx_migrations SET version = 2",
            "UPDATE _sqlx_migrations SET version = 1, success = false",
            "UPDATE _sqlx_migrations SET success = true, checksum = 'changed'",
            "DELETE FROM _sqlx_migrations",
        ] {
            sqlx::query(change).execute(&pool).await?;
            let error = reconcile(&pool, &migrator, false)
                .await
                .expect_err("stale history");
            assert_eq!(error.to_string(), "database.migrations.out-of-date");
        }
        pool.close().await;
        Ok(())
    }
}
