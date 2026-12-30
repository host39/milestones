//! Durable work left by a transaction that removed a vault or a sharing space.

use milestones_core::DomainResult;
use sqlx::PgPool;
use uuid::Uuid;

use crate::repositories::sealed::failed;

#[derive(Clone)]
pub struct PgVaultCleanup(pub PgPool);

impl PgVaultCleanup {
    pub async fn groups(&self, after: Option<Uuid>) -> DomainResult<Vec<Uuid>> {
        sqlx::query_scalar(
            "SELECT id FROM retired_groups WHERE $1::uuid IS NULL OR id > $1 ORDER BY id LIMIT 256",
        )
        .bind(after)
        .fetch_all(&self.0)
        .await
        .map_err(failed)
    }

    pub async fn forget_group(&self, id: Uuid) -> DomainResult<()> {
        sqlx::query("DELETE FROM retired_groups WHERE id = $1")
            .bind(id)
            .execute(&self.0)
            .await
            .map_err(failed)?;
        Ok(())
    }

    pub async fn observed_at(&self) -> DomainResult<i64> {
        let at: Option<i64> = sqlx::query_scalar("SELECT observed_at FROM vault_cleanup WHERE id")
            .fetch_optional(&self.0)
            .await
            .map_err(failed)?;
        // Look back a minute to include concurrent deletes that committed out of order.
        Ok(at.unwrap_or(0).saturating_sub(60_000_000))
    }

    pub async fn observe(&self, at: i64) -> DomainResult<()> {
        sqlx::query(
            "INSERT INTO vault_cleanup (id, observed_at) VALUES (true, $1)
             ON CONFLICT (id) DO UPDATE SET observed_at = GREATEST(vault_cleanup.observed_at, $1)",
        )
        .bind(at)
        .execute(&self.0)
        .await
        .map_err(failed)?;
        Ok(())
    }
}
