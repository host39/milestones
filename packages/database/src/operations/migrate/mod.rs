//! PostgreSQL schema migrations.

mod command;
pub mod seed;

pub use crate::operations::migrate::command::execute;

use milestones_core::BoxError;
use sqlx::migrate::Migrator;

use crate::types::DbPool;

pub static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

/// SQLx checks migration versions and checksums under its PostgreSQL advisory lock.
/// In manual mode, verify application history without DDL. RSAuth checks its own
/// schema when the provider is built.
pub async fn prepare(pool: &DbPool, auto_migrate: bool) -> Result<(), BoxError> {
    if auto_migrate {
        run(pool).await?;
        return Ok(());
    }

    let applied = sqlx::query_as::<_, (i64, Vec<u8>, bool)>(
        "SELECT version, checksum, success FROM _sqlx_migrations ORDER BY version",
    )
    .fetch_all(pool)
    .await?;
    let expected = MIGRATOR
        .iter()
        .filter(|migration| migration.migration_type.is_up_migration())
        .map(|migration| (migration.version, migration.checksum.as_ref(), true));
    if !expected.eq(applied
        .iter()
        .map(|(version, checksum, success)| (*version, checksum.as_slice(), *success)))
    {
        return Err("database.migrations.out_of_date".into());
    }
    Ok(())
}

/// Apply the provider schema first. The count includes only application migrations.
pub async fn run(pool: &DbPool) -> Result<usize, BoxError> {
    rsauth::migrate(pool).await?;
    MIGRATOR.run(pool).await?;
    Ok(MIGRATOR
        .iter()
        .filter(|migration| migration.migration_type.is_up_migration())
        .count())
}
