use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

/// Each hierarchy transaction writes one owner. Take the shared owner lock
/// before graph, attachment and row locks. An exclusive owner lock can then
/// drain all writers without changing the deferred cursor's commit-time order.
pub(super) trait OwnerWrite {
    async fn begin_write(&self, owner: Uuid) -> sqlx::Result<Transaction<'static, Postgres>>;
    async fn begin_exclusive_write(
        &self,
        owner: Uuid,
    ) -> sqlx::Result<Transaction<'static, Postgres>>;
}

impl OwnerWrite for PgPool {
    async fn begin_write(&self, owner: Uuid) -> sqlx::Result<Transaction<'static, Postgres>> {
        begin(
            self,
            owner,
            "SELECT pg_advisory_xact_lock_shared($1, hashtext($2::uuid::text))",
        )
        .await
    }

    async fn begin_exclusive_write(
        &self,
        owner: Uuid,
    ) -> sqlx::Result<Transaction<'static, Postgres>> {
        begin(
            self,
            owner,
            "SELECT pg_advisory_xact_lock($1, hashtext($2::uuid::text))",
        )
        .await
    }
}

async fn begin(
    pool: &PgPool,
    owner: Uuid,
    lock: &'static str,
) -> sqlx::Result<Transaction<'static, Postgres>> {
    // Read committed sees the previous writer's changes after a lock wait.
    let mut tx = pool
        .begin_with("BEGIN ISOLATION LEVEL READ COMMITTED")
        .await?;
    sqlx::query(lock)
        .bind(i32::from_be_bytes(*b"mown"))
        .bind(owner)
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}
