mod common;
#[path = "common/vaults.rs"]
mod fixture;
#[path = "common/sealer.rs"]
mod fixture_keys;

use milestones_core::ChangeRepository;
use milestones_core::domains::sealed::{RecordKind, Sealed, SealedChange, SealedRepository, Space};
use milestones_database::repositories::{PgChangeRepository, PgSealedRepository};
use sqlx::PgPool;
use uuid::Uuid;

use crate::common::{TestResult, owners};
use crate::fixture::vaults;
use crate::fixture_keys::sealer;

const KINDS: [RecordKind; 8] = [
    RecordKind::Goal,
    RecordKind::Project,
    RecordKind::View,
    RecordKind::Field,
    RecordKind::Work,
    RecordKind::Label,
    RecordKind::Dependency,
    RecordKind::Activity,
];

fn change(space: Space, kind: RecordKind, id: Uuid, version: i64, removed: bool) -> SealedChange {
    SealedChange {
        space: space.id,
        history: Some(space.history),
        expected_seq: None,
        id,
        kind,
        version,
        content: Sealed::new("x".repeat(22), "BQA".into()).expect("fixture envelope"),
        removed,
        file: None,
    }
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn committed_envelopes_move_forward_and_failures_leave_the_cursor_alone(
    pool: PgPool,
) -> TestResult {
    let (owner, other) = owners(&pool).await?;
    vaults(&pool, owner, other).await?;
    let changes = PgChangeRepository::new(pool.clone());
    let records = PgSealedRepository::new(pool.clone(), sealer(), None, 1024);
    let account = records.spaces(owner).await?[0];
    assert_eq!(changes.cursor(owner).await?, 0);
    let batch = KINDS.map(|kind| change(account, kind, Uuid::now_v7(), 1, false));
    assert!(records.push(owner, &[account], &batch, None, None).await?);
    assert_eq!(changes.cursor(owner).await?, 1);
    assert_eq!(changes.cursor(other).await?, 0);
    let first = records.records(owner, 0, 3).await?;
    assert_eq!(first.len(), 3);
    let cursor = first.last().expect("first page").seq;
    let next = records.records(owner, cursor, 10).await?;
    assert_eq!(next.len(), 5);
    assert!(next.iter().all(|row| row.seq > cursor));
    assert!(records.records(other, 0, 10).await?.is_empty());

    assert!(!records.push(owner, &[account], &batch, None, None).await?);
    assert_eq!(changes.cursor(owner).await?, 1);
    assert_eq!(records.records(owner, 0, 3).await?, first);

    let edits = batch
        .each_ref()
        .map(|old| change(account, old.kind, old.id, 2, false));
    assert!(records.push(owner, &[account], &edits, None, None).await?);
    let updated = records.records(owner, cursor, 10).await?;
    assert_eq!(updated.len(), batch.len());
    assert!(updated.iter().all(|row| row.seq > 8 && row.version == 2));
    assert_eq!(changes.cursor(owner).await?, 2);

    let deletions = batch
        .each_ref()
        .map(|old| change(account, old.kind, old.id, 3, true));
    assert!(
        records
            .push(owner, &[account], &deletions, None, None)
            .await?
    );
    let deleted = records.records(owner, 16, 10).await?;
    assert_eq!(deleted.len(), batch.len());
    assert!(deleted.iter().all(|row| row.removed && row.version == 3));
    assert_eq!(changes.cursor(owner).await?, 3);

    // Counter overflow must abort the record insert and leave the previous page intact.
    sqlx::query("UPDATE owner_changes SET revision=$1 WHERE owner_id=$2")
        .bind(i64::MAX)
        .bind(owner)
        .execute(&pool)
        .await?;
    let refused = change(account, RecordKind::Goal, Uuid::now_v7(), 1, false);
    assert!(
        records
            .push(owner, &[account], &[refused], None, None)
            .await
            .is_err()
    );
    assert_eq!(changes.cursor(owner).await?, i64::MAX);
    assert_eq!(records.records(owner, 0, 10).await?, deleted);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn parallel_device_writes_each_advance_the_owner_cursor_once(pool: PgPool) -> TestResult {
    let (owner, other) = owners(&pool).await?;
    vaults(&pool, owner, other).await?;
    let changes = PgChangeRepository::new(pool.clone());
    let records = PgSealedRepository::new(pool, sealer(), None, 1024);
    let space = records.spaces(owner).await?[0];
    let first = [change(space, RecordKind::Goal, Uuid::now_v7(), 1, false)];
    let second = [change(space, RecordKind::Project, Uuid::now_v7(), 1, false)];
    let spaces = [space];

    let (one, two) = tokio::join!(
        records.push(owner, &spaces, &first, None, None),
        records.push(owner, &spaces, &second, None, None)
    );
    assert!(one? && two?);
    assert_eq!(changes.cursor(owner).await?, 2);
    assert_eq!(changes.cursor(other).await?, 0);
    let first_page = records.records(owner, 0, 1).await?;
    let second_page = records.records(owner, first_page[0].seq, 1).await?;
    assert_ne!(first_page[0].id, second_page[0].id);
    assert!(second_page[0].seq > first_page[0].seq);
    Ok(())
}
