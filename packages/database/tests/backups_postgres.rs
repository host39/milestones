mod common;
#[path = "common/vaults.rs"]
mod fixture;
#[path = "common/sealer.rs"]
mod fixture_keys;
#[path = "common/records.rs"]
mod fixture_records;
#[path = "common/replacement.rs"]
mod replacement;

use std::future::Future;
use std::time::Duration;

use milestones_core::domains::sealed::{
    BackupAudit, RecordKind, Sealed, SealedChange, SealedRepository, Space, SpaceScope,
};
use milestones_core::{ChangeRepository, PaginationOptions};
use milestones_database::repositories::{
    PgAuditRepository, PgChangeRepository, PgSealedRepository, ReplacementLayout,
};
use sqlx::PgPool;
use tokio::time::{sleep, timeout};
use uuid::Uuid;

use crate::common::{TestResult, owners};
use crate::fixture::vaults;
use crate::fixture_keys::sealer;
use crate::fixture_records::space_records;
use crate::replacement::replace_private;

fn change(account: Space, id: Uuid, version: i64, removed: bool) -> SealedChange {
    SealedChange {
        space: account.id,
        history: Some(account.history),
        expected_seq: None,
        private_repair: false,
        id,
        kind: RecordKind::Goal,
        version,
        content: Sealed::new("x".repeat(22), "BQA".into()).expect("fixture envelope"),
        removed,
        file: None,
    }
}

fn batch(account: Space, ids: &[Uuid]) -> Vec<SealedChange> {
    ids.iter()
        .map(|&id| change(account, id, 1, false))
        .collect()
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn occupied_id_rolls_back_earlier_batches_across_owners(pool: PgPool) -> TestResult {
    let (auth, owner, other) = owners(&pool).await?;
    vaults(&pool, owner, other).await?;
    let repo = PgSealedRepository::new(pool.clone(), auth, sealer(), None, 100_000);
    let changes = PgChangeRepository::new(pool);
    let account = repo.spaces(owner).await?[0];
    let foreign = repo.spaces(other).await?[0];
    let ids = (0..300).map(|_| Uuid::now_v7()).collect::<Vec<_>>();
    let last = *ids.last().unwrap();
    assert!(
        repo.push(other, &[foreign], &batch(foreign, &[last]), None, None)
            .await?
            .is_some()
    );
    assert_eq!(
        repo.push(owner, &[account], &batch(account, &ids), None, None)
            .await
            .unwrap_err()
            .code(),
        "RECORD_ID_RESERVED"
    );
    assert!(
        repo.push(other, &[foreign], &batch(foreign, &ids), None, None)
            .await?
            .is_none()
    );
    assert_eq!(changes.cursor(owner).await?, 0);
    assert_eq!(changes.cursor(other).await?, 1);
    assert!(space_records(&repo, owner, 0, 1000).await?.is_empty());
    assert_eq!(space_records(&repo, other, 0, 1000).await?.len(), 1);
    assert!(
        repo.push(owner, &[account], &batch(account, &ids[..299]), None, None)
            .await?
            .is_some()
    );
    assert_eq!(changes.cursor(owner).await?, 1);
    assert!(
        repo.push(
            other,
            &[foreign],
            &[change(foreign, last, 2, true)],
            None,
            None
        )
        .await?
        .is_some()
    );
    assert_eq!(
        repo.push(owner, &[account], &batch(account, &[last]), None, None)
            .await
            .unwrap_err()
            .code(),
        "RECORD_ID_RESERVED"
    );
    assert_eq!(changes.cursor(owner).await?, 1);
    assert_eq!(changes.cursor(other).await?, 2);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn cursor_failure_rolls_back_merged_envelopes_and_public_reservations(
    pool: PgPool,
) -> TestResult {
    let (auth, owner, other) = owners(&pool).await?;
    vaults(&pool, owner, other).await?;
    let repo = PgSealedRepository::new(pool.clone(), auth, sealer(), None, 100_000);
    let changes = PgChangeRepository::new(pool.clone());
    let account = repo.spaces(owner).await?[0];
    let ids = [Uuid::now_v7(), Uuid::now_v7()];
    sqlx::query("INSERT INTO owner_changes(owner_id,revision) VALUES ($1,$2)")
        .bind(owner)
        .bind(i64::MAX)
        .execute(&pool)
        .await?;
    assert!(
        repo.push(owner, &[account], &batch(account, &ids), None, None)
            .await
            .is_err()
    );
    assert_eq!(changes.cursor(owner).await?, i64::MAX);
    assert!(space_records(&repo, owner, 0, 100).await?.is_empty());
    assert!(repo.backup_collisions(other, &ids).await?.is_empty());
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn restored_tombstone_gets_one_local_position_without_live_content(
    pool: PgPool,
) -> TestResult {
    let (auth, owner, other) = owners(&pool).await?;
    vaults(&pool, owner, other).await?;
    let repo = PgSealedRepository::new(pool.clone(), auth, sealer(), None, 100_000);
    let changes = PgChangeRepository::new(pool);
    let account = repo.spaces(owner).await?[0];
    let id = Uuid::now_v7();
    let tombstone = [change(account, id, 1, true)];
    assert!(
        repo.push(owner, &[account], &tombstone, None, None)
            .await?
            .is_some()
    );
    assert!(
        repo.push(owner, &[account], &tombstone, None, None)
            .await?
            .is_none()
    );
    let page = space_records(&repo, owner, 0, 1).await?;
    assert_eq!(page.len(), 1);
    assert_eq!(page[0].seq, 1);
    assert_eq!(page[0].id, id);
    assert_eq!(page[0].kind, RecordKind::Goal);
    assert!(page[0].removed);
    assert!(space_records(&repo, owner, 1, 1).await?.is_empty());
    assert!(space_records(&repo, other, 0, 1).await?.is_empty());
    assert_eq!(changes.cursor(owner).await?, 1);
    Ok(())
}

const OWNER_ROW: &str = "SELECT owner_id FROM sealed_accounts WHERE owner_id=$1 FOR UPDATE";

async fn behind_barrier<F: Future>(pool: &PgPool, owner: Uuid, write: F) -> F::Output {
    let mut tx = pool.begin().await.expect("begin");
    sqlx::query(OWNER_ROW)
        .bind(owner)
        .execute(&mut *tx)
        .await
        .expect("lock owner row");
    let waiting = async {
        loop {
            let blocked: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT FROM pg_locks w WHERE NOT granted
                 AND pg_backend_pid()=ANY(pg_blocking_pids(w.pid)))",
            )
            .fetch_one(&mut *tx)
            .await
            .expect("observe waiter");
            if blocked {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::pin!(write);
    tokio::select! {
        _ = &mut write => panic!("write bypassed the owner lock"),
        ready = timeout(Duration::from_secs(5), waiting) => ready.expect("writer should queue"),
    }
    tx.rollback().await.expect("release owner row");
    timeout(Duration::from_secs(5), write)
        .await
        .expect("writer should resume")
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn owner_barrier_blocks_replacement_and_regular_writes(pool: PgPool) -> TestResult {
    let (auth, owner, other) = owners(&pool).await?;
    vaults(&pool, owner, other).await?;
    let repo = PgSealedRepository::new(pool.clone(), auth, sealer(), None, 100_000);
    let account = repo.spaces(owner).await?[0];
    let id = Uuid::now_v7();
    assert!(
        behind_barrier(
            &pool,
            owner,
            repo.push(owner, &[account], &batch(account, &[id]), None, None)
        )
        .await?
        .is_some()
    );
    let position = repo.backup_position(owner).await?;
    behind_barrier(
        &pool,
        owner,
        replace_private(
            &repo,
            owner,
            &position,
            &[change(account, id, 2, true)],
            BackupAudit { peer: None },
        ),
    )
    .await?;
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn owner_lock_keeps_other_accounts_independent_and_releases_after_rollback(
    pool: PgPool,
) -> TestResult {
    let (auth, owner, other) = owners(&pool).await?;
    vaults(&pool, owner, other).await?;
    let repo = PgSealedRepository::new(pool.clone(), auth, sealer(), None, 100_000);
    let foreign = repo.spaces(other).await?[0];
    let preview = repo.backup_position(owner).await?;
    let mut lock = pool.begin().await?;
    sqlx::query(OWNER_ROW)
        .bind(owner)
        .execute(&mut *lock)
        .await?;
    let unrelated = [change(foreign, Uuid::now_v7(), 1, false)];
    assert!(
        timeout(
            Duration::from_secs(5),
            repo.push(other, &[foreign], &unrelated, None, None)
        )
        .await??
        .is_some()
    );
    lock.rollback().await?;
    timeout(
        Duration::from_secs(5),
        replace_private(&repo, owner, &preview, &[], BackupAudit { peer: None }),
    )
    .await??;
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_new_space_cannot_cover_a_missing_private_marker(pool: PgPool) -> TestResult {
    let (auth, owner, other) = owners(&pool).await?;
    vaults(&pool, owner, other).await?;
    let repo = PgSealedRepository::new(pool, auth, sealer(), None, 100_000);
    let account = repo.spaces(owner).await?[0];
    let id = Uuid::now_v7();
    repo.push(owner, &[account], &batch(account, &[id]), None, None)
        .await?
        .expect("private goal");
    let expected = repo.backup_position(owner).await?;
    let history = Uuid::now_v7();
    let mut moved = change(account, id, 1, false);
    moved.space = id;
    moved.history = Some(history);
    moved.content.kid = "A".repeat(22);
    let place = rsauth::Membership {
        group: id.into(),
        kid: rsauth::ports::Kid::parse(&moved.content.kid, "kid")?,
        epoch: 1,
        through: None,
        manager: true,
        accepted: true,
    };
    let mut tx = repo.begin_sharing_write().await?;
    let refused = repo
        .replace_sharing_snapshot(
            &mut tx,
            owner,
            &expected,
            &[moved],
            BackupAudit { peer: None },
            ReplacementLayout {
                placements: &[(SpaceScope::Goal(id), history)],
                places: &[place],
            },
        )
        .await
        .expect_err("the private space needs its own marker");
    assert_eq!(refused.code(), "BACKUP_REPLACE_CONFLICT");
    tx.rollback().await?;
    assert_eq!(repo.backup_position(owner).await?, expected);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn competing_replacements_consume_one_preview_and_keep_sync_tombstones(
    pool: PgPool,
) -> TestResult {
    let (auth, owner, other) = owners(&pool).await?;
    vaults(&pool, owner, other).await?;
    let repo = PgSealedRepository::new(pool.clone(), auth, sealer(), None, 100_000);
    let changes = PgChangeRepository::new(pool);
    let account = repo.spaces(owner).await?[0];
    let foreign = repo.spaces(other).await?[0];
    let id = Uuid::now_v7();
    let original = [change(account, id, 1, false)];
    assert!(
        repo.push(owner, &[account], &original, None, None)
            .await?
            .is_some()
    );
    let position = repo.backup_position(owner).await?;
    let tombstones = [change(account, id, 2, true)];
    let (first, second) = tokio::join!(
        replace_private(
            &repo,
            owner,
            &position,
            &tombstones,
            BackupAudit { peer: None }
        ),
        replace_private(
            &repo,
            owner,
            &position,
            &tombstones,
            BackupAudit { peer: None }
        ),
    );
    assert_ne!(first.is_ok(), second.is_ok());
    let page = space_records(&repo, owner, 1, 5).await?;
    assert_eq!(page.len(), 1);
    assert_eq!(page[0].id, id);
    assert!(page[0].removed);
    assert_eq!(page[0].version, 2);
    assert!(
        repo.push(owner, &[account], &original, None, None)
            .await
            .is_err()
    );
    assert_eq!(
        repo.push(other, &[foreign], &batch(foreign, &[id]), None, None)
            .await
            .unwrap_err()
            .code(),
        "RECORD_ID_RESERVED"
    );
    let current = repo.backup_position(owner).await?;
    replace_private(&repo, owner, &current, &[], BackupAudit { peer: None }).await?;
    assert!(
        replace_private(&repo, owner, &current, &[], BackupAudit { peer: None })
            .await
            .is_err()
    );
    assert!(changes.cursor(owner).await? > current.owned_revision);
    assert_eq!(changes.cursor(other).await?, 0);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn restore_requires_a_successful_audit_write(pool: PgPool) -> TestResult {
    let (auth, owner, other) = owners(&pool).await?;
    vaults(&pool, owner, other).await?;
    let repo = PgSealedRepository::new(pool.clone(), auth, sealer(), None, 100_000);
    let cursor = PgChangeRepository::new(pool.clone());
    let space = repo.spaces(owner).await?[0];
    let id = Uuid::now_v7();
    let changes = [change(space, id, 1, false)];
    let audit = BackupAudit {
        peer: Some("192.0.2.123".parse()?),
    };
    sqlx::query("ALTER TABLE security_audit ADD CONSTRAINT reject_restore CHECK (false) NOT VALID")
        .execute(&pool)
        .await?;
    assert!(
        repo.push(owner, &[space], &changes, None, Some(audit))
            .await
            .is_err()
    );
    assert_eq!(cursor.cursor(owner).await?, 0);
    assert!(space_records(&repo, owner, 0, 100).await?.is_empty());
    assert!(repo.backup_collisions(other, &[id]).await?.is_empty());
    sqlx::query("ALTER TABLE security_audit DROP CONSTRAINT reject_restore")
        .execute(&pool)
        .await?;
    assert!(
        repo.push(owner, &[space], &changes, None, Some(audit))
            .await?
            .is_some()
    );
    assert_eq!(cursor.cursor(owner).await?, 1);
    let raw: Vec<u8> = sqlx::query_scalar("SELECT peer_address FROM security_audit")
        .fetch_one(&pool)
        .await?;
    assert!(
        !raw.windows(b"192.0.2.123".len())
            .any(|part| part == b"192.0.2.123")
    );
    let events = PgAuditRepository::new(pool, sealer())
        .list(Some("backup.restore"), PaginationOptions::default())
        .await?;
    assert_eq!(events.total, 1);
    let logged = &events.items[0];
    assert_eq!(logged.actor_id, owner);
    assert_eq!(logged.event_type, "backup.restore");
    assert_eq!(logged.outcome, "succeeded");
    assert_eq!(logged.peer_address.as_deref(), Some("192.0.2.123"));
    Ok(())
}
