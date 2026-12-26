use milestones_core::DomainError;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

pub const ATTACHMENT_QUOTA_EXCEEDED: &str = "ATTACHMENT_QUOTA_EXCEEDED";

pub(crate) fn exceeded() -> DomainError {
    DomainError::business_rule(
        "This upload would exceed your attachment storage limit.",
        ATTACHMENT_QUOTA_EXCEEDED,
    )
}

pub(super) async fn lock_owner(
    tx: &mut Transaction<'_, Postgres>,
    owner: Uuid,
) -> sqlx::Result<()> {
    // The next READ COMMITTED statement sees the previous holder's commit.
    sqlx::query("SELECT pg_advisory_xact_lock($1, hashtext($2::uuid::text))")
        .bind(i32::from_be_bytes(*b"mquo"))
        .bind(owner)
        .execute(&mut **tx)
        .await?;
    Ok(())
}
