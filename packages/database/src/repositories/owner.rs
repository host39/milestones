use sqlx::{Database, PgPool, Postgres, Sqlite, SqlitePool, Transaction};
use uuid::Uuid;

/// Each hierarchy transaction writes one owner. Take the shared owner lock
/// before graph, attachment and row locks. An exclusive owner lock can then
/// drain all writers without changing the deferred cursor's commit-time order.
pub(super) trait OwnerWrite<DB: Database> {
    async fn begin_write(&self, owner: Uuid) -> sqlx::Result<Transaction<'static, DB>>;
}

impl OwnerWrite<Postgres> for PgPool {
    async fn begin_write(&self, owner: Uuid) -> sqlx::Result<Transaction<'static, Postgres>> {
        // The first read after a lock wait must see the previous writer's commit.
        let mut tx = self
            .begin_with("BEGIN ISOLATION LEVEL READ COMMITTED")
            .await?;
        sqlx::query("SELECT pg_advisory_xact_lock_shared($1, hashtext($2::uuid::text))")
            .bind(i32::from_be_bytes(*b"mown"))
            .bind(owner)
            .execute(&mut *tx)
            .await?;
        Ok(tx)
    }
}

impl OwnerWrite<Sqlite> for SqlitePool {
    async fn begin_write(&self, _: Uuid) -> sqlx::Result<Transaction<'static, Sqlite>> {
        // SQLite reserves the database's single writer before the first read.
        self.begin_with("BEGIN IMMEDIATE").await
    }
}
