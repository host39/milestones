//! Separate schema migrations for PostgreSQL and bundled SQLite.
//! The deployment binary currently runs PostgreSQL migrations and readonly grants.

pub mod seed;

use sqlx::migrate::{MigrateError, Migrator};

use crate::types::DbPool;

pub static MIGRATOR: Migrator = sqlx::migrate!("./migrations");
pub static SQLITE_MIGRATOR: Migrator = sqlx::migrate!("./migrations_sqlite");

/// Applies pending migrations and returns how many the binary embeds in total.
pub async fn run(pool: &DbPool) -> Result<usize, MigrateError> {
    MIGRATOR.run(pool).await?;
    Ok(MIGRATOR.iter().count())
}
