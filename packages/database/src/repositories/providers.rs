use milestones_core::{DomainError, DomainResult};
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

#[derive(Clone)]
pub struct PgProviderRepository(PgPool);

#[derive(FromRow)]
pub struct ProviderMetadata {
    pub provider: String,
    pub model: String,
    pub base_url: Option<String>,
    pub has_api_key: bool,
}

/// The envelope is only fetched for a single authenticated provider operation.
#[derive(FromRow)]
pub struct ProviderConnection {
    pub model: String,
    pub base_url: Option<String>,
    pub sealed_key: Option<Vec<u8>>,
}

// Do not attach driver diagnostics (which can contain the failing row) to logs.
fn failed(_: sqlx::Error) -> DomainError {
    DomainError::internal("database.providers.failed", "Provider storage unavailable")
}

impl PgProviderRepository {
    pub fn new(pool: PgPool) -> Self {
        Self(pool)
    }

    pub async fn connection(
        &self,
        owner: Uuid,
        provider: &str,
    ) -> DomainResult<Option<ProviderConnection>> {
        sqlx::query_as(
            "SELECT model, base_url, sealed_key FROM ai_providers WHERE owner_id=$1 AND provider=$2",
        )
        .bind(owner)
        .bind(provider)
        .fetch_optional(&self.0)
        .await
        .map_err(failed)
    }

    pub async fn list(&self, owner: Uuid) -> DomainResult<Vec<ProviderMetadata>> {
        sqlx::query_as(
            "SELECT provider, model, base_url, sealed_key IS NOT NULL AS has_api_key
             FROM ai_providers WHERE owner_id = $1 ORDER BY provider",
        )
        .bind(owner)
        .fetch_all(&self.0)
        .await
        .map_err(failed)
    }

    pub async fn replace(
        &self,
        owner: Uuid,
        provider: &str,
        model: &str,
        base_url: Option<&str>,
        sealed_key: Option<&[u8]>,
    ) -> DomainResult<ProviderMetadata> {
        sqlx::query_as(
            "INSERT INTO ai_providers (owner_id, provider, model, base_url, sealed_key)
             VALUES ($1, $2, $3, $4, $5)
             ON CONFLICT (owner_id, provider) DO UPDATE SET
                model = EXCLUDED.model, base_url = EXCLUDED.base_url,
                sealed_key = EXCLUDED.sealed_key
             RETURNING provider, model, base_url, sealed_key IS NOT NULL AS has_api_key",
        )
        .bind(owner)
        .bind(provider)
        .bind(model)
        .bind(base_url)
        .bind(sealed_key)
        .fetch_one(&self.0)
        .await
        .map_err(failed)
    }

    pub async fn remove(&self, owner: Uuid, provider: &str) -> DomainResult<()> {
        sqlx::query("DELETE FROM ai_providers WHERE owner_id = $1 AND provider = $2")
            .bind(owner)
            .bind(provider)
            .execute(&self.0)
            .await
            .map_err(failed)?;
        Ok(())
    }
}
