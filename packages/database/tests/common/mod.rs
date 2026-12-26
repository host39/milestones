//! Test users for SQLx's disposable PostgreSQL databases.

use milestones_core::BoxError;
use milestones_database::operations::migrate;
use rsauth::opaque::{Registration, generate_setup};
use rsauth::ports::{RandomTokens, TokenIssuer};
use rsauth::{AuthConfig, ClientInfo, EncryptionConfig, Invitee, Principal, Role, RsAuth, UserId};
use sqlx::PgPool;
use uuid::Uuid;

pub type TestResult = Result<(), BoxError>;

pub async fn administrator(pool: &PgPool) -> Result<(RsAuth, Principal), BoxError> {
    migrate::prepare(pool, true).await?;
    let setup = RandomTokens.issue().0;
    let encryption_key = RandomTokens.issue().0;
    let config = AuthConfig::builder()
        .encryption(
            rsauth::EncryptionConfig::new(rsauth::testing::Fakes::ENCRYPTION_KEY)
                .expect("test encryption key"),
        )
        .public_url("https://app.example.org")
        .setup_token(setup.expose())
        .opaque_setup(generate_setup())
        .encryption(EncryptionConfig::new(encryption_key.expose())?)
        .build()?;
    let auth = RsAuth::builder()
        .pool(pool.clone())
        .config(config)
        .build()
        .await?;

    let password = RandomTokens.issue().0;
    let opaque = auth.opaque().expect("password sign-in enabled");
    let (registration, request) = Registration::start(password.expose())?;
    let step = opaque.register_start("root", &request).await?;
    let upload = registration.finish(password.expose(), &step.response)?;
    let signed = opaque
        .register_finish(
            step.token.expose(),
            "Root",
            Some(setup.expose()),
            &upload.upload,
            &ClientInfo::new(None, "database tests"),
        )
        .await?;
    let actor = auth.service().verify(signed.token.expose()).await?;
    Ok((auth, actor))
}

pub async fn invite(auth: &RsAuth, actor: &Principal, name: &str) -> Result<UserId, BoxError> {
    let invitee = Invitee::new(name, name, Role::User)?;
    Ok(auth.admin().invite(actor, invitee).await?.user.id)
}

pub async fn owners(pool: &PgPool) -> Result<(Uuid, Uuid), BoxError> {
    let (auth, actor) = administrator(pool).await?;
    let owner = invite(&auth, &actor, "owner").await?;
    let other = invite(&auth, &actor, "other").await?;
    Ok((owner.as_uuid(), other.as_uuid()))
}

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
