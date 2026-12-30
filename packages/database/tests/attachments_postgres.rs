mod common;
#[path = "common/vaults.rs"]
mod fixture;
#[path = "common/sealer.rs"]
mod fixture_keys;

use std::time::Duration;

use milestones_core::domains::sealed::{ObservedAccount, SealedFile, SealedRepository};
use milestones_database::repositories::{
    AttachmentState, PgAttachmentRepository, PgSealedRepository,
};
use sqlx::PgPool;
use tokio::time::{sleep, timeout};
use uuid::Uuid;

use crate::common::{TestResult, owners};
use crate::fixture::vaults;
use crate::fixture_keys::sealer;

const QUOTA_LOCK: i32 = i32::from_be_bytes(*b"mquo");

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn owner_quota_serializes_reservations_without_blocking_another_account(
    pool: PgPool,
) -> TestResult {
    let (_, owner, other) = owners(&pool).await?;
    vaults(&pool, owner, other).await?;
    let uploads = PgAttachmentRepository::new(pool.clone());
    let mut gate = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock($1, hashtext($2::uuid::text))")
        .bind(QUOTA_LOCK)
        .bind(owner)
        .execute(&mut *gate)
        .await?;

    let release = async {
        loop {
            let waiting: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM pg_locks WHERE locktype='advisory' AND NOT granted
                 AND pg_backend_pid()=ANY(pg_blocking_pids(pid))",
            )
            .fetch_one(&mut *gate)
            .await?;
            if waiting == 2 {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
        let other_id = Uuid::now_v7();
        assert_eq!(
            uploads
                .reserve_upload(other, other_id, Some(7), 7, 7)
                .await?,
            7
        );
        gate.rollback().await?;
        Ok::<_, milestones_core::BoxError>(())
    };
    let [first, second, third] = std::array::from_fn(|_| Uuid::now_v7());
    let (left, right, released) = timeout(Duration::from_secs(10), async {
        tokio::join!(
            uploads.reserve_upload(owner, first, Some(7), 4, 4),
            uploads.reserve_upload(owner, second, Some(7), 4, 4),
            release
        )
    })
    .await?;
    released?;
    let (winner, rejected) = match (left, right) {
        (Ok(4), Err(error)) => (first, error),
        (Err(error), Ok(4)) => (second, error),
        result => panic!("expected exactly one reservation: {result:?}"),
    };
    assert_eq!(rejected.code(), "ATTACHMENT_QUOTA_EXCEEDED");
    assert_eq!(
        uploads.reserve_upload(owner, third, Some(7), 3, 3).await?,
        3
    );
    assert!(uploads.abandon_upload(owner, winner).await?);
    assert_eq!(
        uploads.reserve_upload(owner, third, Some(7), 7, 7).await?,
        7
    );
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn ciphertext_retirement_releases_quota_only_for_unreferenced_files(
    pool: PgPool,
) -> TestResult {
    let (auth, owner, other) = owners(&pool).await?;
    vaults(&pool, owner, other).await?;
    let uploads = PgAttachmentRepository::new(pool.clone());
    let records = PgSealedRepository::new(pool.clone(), auth, sealer(), Some(8), 1024);
    let account = records.spaces(owner).await?[0];
    let actor = ObservedAccount {
        id: owner,
        history: account.history,
    };
    let [live, expired, staged] = std::array::from_fn(|_| Uuid::now_v7());

    for id in [live, expired] {
        assert_eq!(uploads.reserve_upload(owner, id, Some(8), 4, 4).await?, 4);
        records
            .add_file(actor, owner, id, SealedFile { owner, size: 4 })
            .await?;
    }
    assert!(uploads.pending_uploads().await?.is_empty());
    assert_eq!(
        uploads
            .reserve_upload(owner, staged, Some(8), 1, 1)
            .await
            .unwrap_err()
            .code(),
        "ATTACHMENT_QUOTA_EXCEEDED"
    );

    sqlx::query(
        "INSERT INTO sealed_records(space_id,id,seq,kind,version,kid,sealed,file_id)
         VALUES ($1,uuidv7(),1,'attachment',1,repeat('A',22),'AAA',$2)",
    )
    .bind(owner)
    .bind(live)
    .execute(&pool)
    .await?;
    sqlx::query("UPDATE sealed_files SET created_at=now()-interval '2 days' WHERE owner_id=$1")
        .bind(owner)
        .execute(&pool)
        .await?;
    uploads.retire_unused_files().await?;

    let storage = uploads.storage_id().await?;
    assert_eq!(uploads.retired_files(storage).await?, [(owner, expired)]);
    let states = uploads.file_states(storage, &[live, expired]).await?;
    assert!(states.contains(&(live, AttachmentState::Live { owner, size: 4 })));
    assert!(states.contains(&(expired, AttachmentState::Missing)));
    assert_eq!(
        uploads.reserve_upload(owner, staged, Some(8), 4, 4).await?,
        4
    );
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn ciphertext_owner_quota_fails_closed_on_existing_sum_overflow(pool: PgPool) -> TestResult {
    let (_, owner, other) = owners(&pool).await?;
    vaults(&pool, owner, other).await?;
    sqlx::query(
        "INSERT INTO sealed_files(id,owner_id,byte_size) VALUES (uuidv7(),$1,$2),(uuidv7(),$1,1)",
    )
    .bind(owner)
    .bind(i64::MAX)
    .execute(&pool)
    .await?;
    let uploads = PgAttachmentRepository::new(pool);
    let rejected = uploads
        .reserve_upload(owner, Uuid::now_v7(), Some(8), 1, 1)
        .await
        .unwrap_err();
    assert_eq!(rejected.code(), "INTERNAL_ERROR");
    assert!(uploads.pending_uploads().await?.is_empty());
    Ok(())
}
