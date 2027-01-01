mod common;
#[path = "common/vaults.rs"]
mod fixture;
#[path = "common/sealer.rs"]
mod fixture_keys;

use milestones_core::domains::sealed::{ObservedAccount, SealedRepository};
use milestones_database::repositories::{INVITATION_HANDLE_FIELD, PgSealedRepository};
use rsauth::UserId;
use sqlx::PgPool;
use uuid::Uuid;

use crate::common::{TestResult, owners};
use crate::fixture::vaults;
use crate::fixture_keys::sealer;

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn pending_handle_opens_only_for_its_invitation_and_is_erased_on_acceptance(
    pool: PgPool,
) -> TestResult {
    let (auth, owner, recipient) = owners(&pool).await?;
    vaults(&pool, owner, recipient).await?;
    let sealer = sealer();
    let records = PgSealedRepository::new(pool.clone(), auth, sealer.clone(), None, 1024);
    let other = ObservedAccount {
        id: recipient,
        history: records.spaces(recipient).await?[0].history,
    };
    let message = "private-contact@example.test";
    let [good, wrong] = std::array::from_fn(|_| Uuid::now_v7());
    for id in [good, wrong] {
        sqlx::query("INSERT INTO sealed_spaces (id, owner_id, kind) VALUES ($1, $2, 'goal')")
            .bind(id)
            .bind(owner)
            .execute(&pool)
            .await?;
        let place =
            INVITATION_HANDLE_FIELD.at(UserId::from(recipient), format!("({id},{recipient})"));
        let handle = sealer.seal(&place, message.as_bytes());
        sqlx::query(
            "INSERT INTO sealed_members (space_id, account_id, role, invited_as)
                     VALUES ($1, $2, 'viewer', $3)",
        )
        .bind(id)
        .bind(recipient)
        .bind(handle)
        .execute(&pool)
        .await?;
    }
    let pending = records.members(&[good]).await?;
    assert_eq!(pending[0].invited_as.as_deref(), Some(message));
    let ciphertext: Vec<u8> =
        sqlx::query_scalar("SELECT invited_as FROM sealed_members WHERE space_id=$1")
            .bind(good)
            .fetch_one(&pool)
            .await?;
    assert!(
        !ciphertext
            .windows(message.len())
            .any(|value| value == message.as_bytes())
    );
    sqlx::query("UPDATE sealed_members SET invited_as=$2 WHERE space_id=$1")
        .bind(wrong)
        .bind(ciphertext)
        .execute(&pool)
        .await?;
    assert!(
        records.members(&[wrong]).await.is_err(),
        "a handle copied to a different space must fail closed"
    );

    assert!(records.accept(other, good).await?);
    let accepted = records.members(&[good]).await?;
    assert_eq!(accepted[0].invited_as, None);
    let recorded: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT invited_as FROM sealed_members WHERE space_id=$1")
            .bind(good)
            .fetch_one(&pool)
            .await?;
    assert_eq!(recorded, None);
    Ok(())
}
