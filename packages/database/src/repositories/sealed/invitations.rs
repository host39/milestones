use milestones_core::domains::sharing::limit::MAX_PENDING;
use milestones_core::{DomainError, DomainResult};
use rsauth::{Place, SealedField, UserId};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::repositories::sealed::failed;

pub const INVITATION_HANDLE_FIELD: SealedField =
    SealedField::new("invitation-handle", "public.sealed_members", "invited_as");

pub(super) fn invitation_place(space: Uuid, account: Uuid) -> Place {
    INVITATION_HANDLE_FIELD.at(UserId::from(account), format!("({space},{account})"))
}

/// Serialize admissions for one recipient. The count must use a fresh statement
/// snapshot after waiting for any earlier invitation to commit.
pub(super) async fn reserve_invitation(
    tx: &mut Transaction<'_, Postgres>,
    recipient: Uuid,
) -> DomainResult<()> {
    sqlx::query("SELECT pg_advisory_xact_lock($1, hashtext($2::uuid::text))")
        .bind(i32::from_be_bytes(*b"minv"))
        .bind(recipient)
        .execute(&mut **tx)
        .await
        .map_err(failed)?;
    let pending: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM (
            SELECT 1 FROM sealed_members WHERE account_id = $1 AND accepted_at IS NULL
            LIMIT $2
         ) pending",
    )
    .bind(recipient)
    .bind(MAX_PENDING)
    .fetch_one(&mut **tx)
    .await
    .map_err(failed)?;
    if pending >= MAX_PENDING {
        return Err(DomainError::business_rule(
            "This person has too many open invitations.",
            "TOO_MANY_INVITATIONS",
        ));
    }
    Ok(())
}
