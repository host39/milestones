mod common;
#[path = "common/vaults.rs"]
mod fixture;
#[path = "common/sealer.rs"]
mod fixture_keys;

use milestones_core::domains::sealed::{ObservedAccount, SealedRepository, SpaceScope};
use milestones_core::{NewMember, Role};
use milestones_database::repositories::PgSealedRepository;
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
    let records = PgSealedRepository::new(pool.clone(), auth, sealer(), None, 1024);
    let actor = ObservedAccount {
        id: owner,
        history: records.spaces(owner).await?[0].history,
    };
    let other = ObservedAccount {
        id: recipient,
        history: records.spaces(recipient).await?[0].history,
    };
    let message = "private-contact@example.test";
    let member = NewMember {
        account: recipient,
        role: Role::Viewer,
        invited_as: message.into(),
    };
    let [good, wrong] = std::array::from_fn(|_| Uuid::now_v7());
    for id in [good, wrong] {
        assert!(
            records
                .save_space(actor, id, SpaceScope::Goal(Uuid::now_v7()))
                .await?
                .is_some()
        );
        let target = records
            .spaces(owner)
            .await?
            .into_iter()
            .find(|space| space.id == id)
            .expect("fixture goal");
        assert!(records.invite(actor, &target, &member, None).await?);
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
