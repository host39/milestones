use async_trait::async_trait;
use milestones_core::{ChangeRepository, DomainError, DomainResult};
use sqlx::{PgPool, SqlitePool};
use uuid::Uuid;

const CURSOR: &str = "SELECT revision FROM owner_changes WHERE owner_id = $1";

macro_rules! repository {
    ($name:ident, $pool:ty) => {
        #[derive(Clone, Debug)]
        pub struct $name {
            pool: $pool,
        }

        impl $name {
            pub fn new(pool: $pool) -> Self {
                Self { pool }
            }
        }

        #[async_trait]
        impl ChangeRepository for $name {
            async fn cursor(&self, owner: Uuid) -> DomainResult<i64> {
                let revision = sqlx::query_scalar::<_, i64>(CURSOR)
                    .bind(owner)
                    .fetch_optional(&self.pool)
                    .await
                    .map_err(|err| DomainError::internal("database.changes.read.failed", err))?;
                Ok(revision.unwrap_or(0))
            }
        }
    };
}

repository!(PgChangeRepository, PgPool);
repository!(SqliteChangeRepository, SqlitePool);
