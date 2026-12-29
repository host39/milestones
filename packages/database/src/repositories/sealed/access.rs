//! Application locks for operations that consult RSAuth before a separate write.

use std::time::Duration;

use milestones_core::{DomainError, DomainResult};
use sqlx::{PgPool, Postgres, Transaction, postgres::PgPoolOptions};
use uuid::Uuid;

pub struct KeyWrites(PgPool);

/// Hold through admission and commit. PostgreSQL releases these locks with the transaction.
pub struct KeyWriteGuard {
    tx: Transaction<'static, Postgres>,
}

impl KeyWriteGuard {
    /// Wait for PostgreSQL to release the shared locks before requesting an exclusive lock.
    pub async fn release(self) -> DomainResult<()> {
        self.tx.rollback().await.map_err(lock_error)
    }
}

impl KeyWrites {
    pub fn new(db: &PgPool) -> Self {
        // A lock holder must leave connections available for RSAuth's own transactions.
        Self(
            PgPoolOptions::new()
                .max_connections(4)
                .acquire_timeout(Duration::from_secs(5))
                .connect_lazy_with((*db.connect_options()).clone()),
        )
    }

    pub async fn lock(
        &self,
        ids: impl IntoIterator<Item = Uuid>,
        exclusive: bool,
    ) -> DomainResult<KeyWriteGuard> {
        let mut tx = self.0.begin().await.map_err(lock_error)?;
        let ids = ids.into_iter().collect::<Vec<_>>();
        let query = if exclusive {
            "SELECT pg_try_advisory_xact_lock($1, $2)"
        } else {
            "SELECT pg_try_advisory_xact_lock_shared($1, $2)"
        };
        let keys = sqlx::query_scalar::<_, i32>(
            "SELECT DISTINCT hashtext(id::text) AS key FROM unnest($1::uuid[]) AS entries(id) ORDER BY key",
        ).bind(ids).fetch_all(&mut *tx).await.map_err(lock_error)?;
        for key in keys {
            let acquired: bool = sqlx::query_scalar(query)
                .bind(i32::from_be_bytes(*b"mvlt"))
                .bind(key)
                .fetch_one(&mut *tx)
                .await
                .map_err(lock_error)?;
            if !acquired {
                return Err(DomainError::business_rule(
                    "The account or sharing keys are changing. Try again.",
                    "ENCRYPTION_BUSY",
                ));
            }
        }
        Ok(KeyWriteGuard { tx })
    }
}

fn lock_error(error: sqlx::Error) -> DomainError {
    DomainError::internal("database.encryption.write-lock.failed", error)
}
