use async_trait::async_trait;
use milestones_core::{ChangeRepository, DomainError, DomainResult};
use sqlx::PgPool;
use uuid::Uuid;

// Moves with every account whose goals or projects this one can open, and with its invitations.
// Clients only compare it with the last value they saw.
const CURSOR: &str = "SELECT (
       (SELECT COALESCE(SUM(c.revision), 0) FROM owner_changes c
        WHERE c.owner_id = $1 OR c.owner_id IN (
          SELECT a.owner_id FROM sealed_access a WHERE a.account_id = $1))
       + (SELECT COUNT(*) FROM sealed_members m WHERE m.account_id = $1 AND m.accepted_at IS NULL)
     )::bigint";

#[derive(Clone, Debug)]
pub struct PgChangeRepository {
    pool: PgPool,
}

impl PgChangeRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl ChangeRepository for PgChangeRepository {
    async fn cursor(&self, owner: Uuid) -> DomainResult<i64> {
        sqlx::query_scalar(CURSOR)
            .bind(owner)
            .fetch_one(&self.pool)
            .await
            .map_err(|err| DomainError::internal("database.changes.read.failed", err))
    }
}
