//! Separate schema migrations for PostgreSQL and bundled SQLite.
//! The deployment binary currently runs PostgreSQL migrations and readonly grants.

pub mod seed;

use milestones_core::BoxError;
use sqlx::migrate::Migrator;

use crate::types::DbPool;

pub static MIGRATOR: Migrator = sqlx::migrate!("./migrations");
pub static SQLITE_MIGRATOR: Migrator = sqlx::migrate!("./migrations_sqlite");

/// Apply the provider schema first. The count includes only application migrations.
pub async fn run(pool: &DbPool) -> Result<usize, BoxError> {
    rsauth::migrate(pool).await?;
    MIGRATOR.run(pool).await?;
    Ok(MIGRATOR.iter().count())
}
