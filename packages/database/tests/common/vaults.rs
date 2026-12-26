use sqlx::PgPool;
use uuid::Uuid;

/// Seed just the foreign-key graph. The vault service tests exercise the keys and envelopes.
pub async fn vaults(pool: &PgPool, owner: Uuid, other: Uuid) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO auth.vaults(created_at, updated_at, epoch, user_id, kid, verifier, seal, scheme)
         SELECT now(), now(), 1, id, 'test', 'test', 'test', 'rsauth/v1'
         FROM auth.users WHERE id IN ($1, $2)
         ON CONFLICT DO NOTHING",
    )
    .bind(owner)
    .bind(other)
    .execute(pool)
    .await?;
    sqlx::query(
        "INSERT INTO sealed_accounts(owner_id)
         SELECT user_id FROM auth.vaults WHERE user_id IN ($1,$2)",
    )
    .bind(owner)
    .bind(other)
    .execute(pool)
    .await?;
    sqlx::query(
        "INSERT INTO sealed_spaces(id, owner_id, kind)
         SELECT owner_id, owner_id, 'account' FROM sealed_accounts WHERE owner_id IN ($1,$2)",
    )
    .bind(owner)
    .bind(other)
    .execute(pool)
    .await?;
    Ok(())
}
