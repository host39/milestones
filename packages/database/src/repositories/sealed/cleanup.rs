//! Durable work left by a transaction that removed a vault or a sharing space.

use jiff::Timestamp;
use milestones_core::DomainResult;
use sqlx::PgPool;
use uuid::Uuid;

use super::failed;

#[derive(Clone)]
pub struct PgVaultCleanup(pub PgPool);

impl PgVaultCleanup {
    pub async fn groups(&self) -> DomainResult<Vec<Uuid>> {
        sqlx::query_scalar("SELECT id FROM retired_groups ORDER BY id LIMIT 256")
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

    pub async fn observed_at(&self) -> DomainResult<Timestamp> {
        let at: Option<i64> = sqlx::query_scalar("SELECT observed_at FROM vault_cleanup WHERE id")
            .fetch_optional(&self.0)
            .await
            .map_err(failed)?;
        // Look back a minute to include concurrent deletes that committed out of order.
        Timestamp::from_microsecond(at.unwrap_or(0).saturating_sub(60_000_000))
            .map_err(super::invalid)
    }

    pub async fn observe(&self, at: Timestamp) -> DomainResult<()> {
        sqlx::query(
            "INSERT INTO vault_cleanup (id, observed_at) VALUES (true, $1)
             ON CONFLICT (id) DO UPDATE SET observed_at = GREATEST(vault_cleanup.observed_at, $1)",
        )
        .bind(at.as_microsecond())
        .execute(&self.0)
        .await
        .map_err(failed)?;
        Ok(())
    }
}
