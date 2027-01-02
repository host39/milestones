mod common;
#[path = "common/vaults.rs"]
mod fixture;
#[path = "common/sealer.rs"]
mod fixture_keys;
#[path = "common/records.rs"]
mod fixture_records;

use milestones_core::ChangeRepository;
use milestones_core::domains::sealed::{RecordKind, Sealed, SealedChange, SealedRepository, Space};
use milestones_database::repositories::{PgChangeRepository, PgSealedRepository};
use sqlx::PgPool;
use uuid::Uuid;

use crate::common::{TestResult, owners};
use crate::fixture::vaults;
use crate::fixture_keys::sealer;
use crate::fixture_records::space_records;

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
        private_repair: false,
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
    let (auth, owner, other) = owners(&pool).await?;
    vaults(&pool, owner, other).await?;
    let changes = PgChangeRepository::new(pool.clone());
    let records = PgSealedRepository::new(pool.clone(), auth, sealer(), None, 1024);
    let account = records.spaces(owner).await?[0];
    assert_eq!(changes.cursor(owner).await?, 0);
    let batch = KINDS.map(|kind| change(account, kind, Uuid::now_v7(), 1, false));
    assert!(
        records
            .push(owner, &[account], &batch, None, None)
            .await?
            .is_some()
    );
    assert_eq!(changes.cursor(owner).await?, 1);
    assert_eq!(changes.cursor(other).await?, 0);
    let first = space_records(&records, owner, 0, 3).await?;
    assert_eq!(first.len(), 3);
    let cursor = first.last().expect("first page").seq;
    let next = space_records(&records, owner, cursor, 10).await?;
    assert_eq!(next.len(), 5);
    assert!(next.iter().all(|row| row.seq > cursor));
    assert!(space_records(&records, other, 0, 10).await?.is_empty());

    assert!(
        records
            .push(owner, &[account], &batch, None, None)
            .await?
            .is_none()
    );
    assert_eq!(changes.cursor(owner).await?, 1);
    assert_eq!(space_records(&records, owner, 0, 3).await?, first);

    let edits = batch
        .each_ref()
        .map(|old| change(account, old.kind, old.id, 2, false));
    assert!(
        records
            .push(owner, &[account], &edits, None, None)
            .await?
            .is_some()
    );
    let updated = space_records(&records, owner, cursor, 10).await?;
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
            .is_some()
    );
    let deleted = space_records(&records, owner, 16, 10).await?;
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
    assert_eq!(space_records(&records, owner, 0, 10).await?, deleted);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn parallel_device_writes_each_advance_the_owner_cursor_once(pool: PgPool) -> TestResult {
    let (auth, owner, other) = owners(&pool).await?;
    vaults(&pool, owner, other).await?;
    let changes = PgChangeRepository::new(pool.clone());
    let records = PgSealedRepository::new(pool, auth, sealer(), None, 1024);
    let space = records.spaces(owner).await?[0];
    let first = [change(space, RecordKind::Goal, Uuid::now_v7(), 1, false)];
    let second = [change(space, RecordKind::Project, Uuid::now_v7(), 1, false)];
    let spaces = [space];

    let (one, two) = tokio::join!(
        records.push(owner, &spaces, &first, None, None),
        records.push(owner, &spaces, &second, None, None)
    );
    let one = one?.expect("first write");
    let two = two?.expect("second write");
    assert_eq!(one.len(), 1);
    assert_eq!(two.len(), 1);
    for position in [one[0], two[0]] {
        assert_eq!(position.id, space.id);
        assert_eq!(position.history, space.history);
    }
    let mut committed = [one[0].seq, two[0].seq];
    committed.sort_unstable();
    assert_eq!(committed, [1, 2]);
    assert_eq!(changes.cursor(owner).await?, 2);
    assert_eq!(changes.cursor(other).await?, 0);
    let first_page = space_records(&records, owner, 0, 1).await?;
    let second_page = space_records(&records, owner, first_page[0].seq, 1).await?;
    assert_ne!(first_page[0].id, second_page[0].id);
    assert!(second_page[0].seq > first_page[0].seq);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn displacing_the_last_reference_retires_only_the_file_used_by_that_write(
    pool: PgPool,
) -> TestResult {
    let (auth, owner, other) = owners(&pool).await?;
    vaults(&pool, owner, other).await?;
    let records = PgSealedRepository::new(pool.clone(), auth, sealer(), None, 1024);
    let account = records.spaces(owner).await?[0];
    let [old, replacement, staged] = [Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7()];
    sqlx::query("INSERT INTO sealed_files (id,owner_id,byte_size) SELECT id,$1,8 FROM unnest($2::uuid[]) AS id")
        .bind(owner)
        .bind([old, replacement, staged])
        .execute(&pool)
        .await?;

    let mut first = change(account, RecordKind::Attachment, Uuid::now_v7(), 1, false);
    let mut second = change(account, RecordKind::Attachment, Uuid::now_v7(), 1, false);
    first.file = Some(old);
    second.file = Some(old);
    assert!(
        records
            .push(
                owner,
                &[account],
                &[first.clone(), second.clone()],
                None,
                None
            )
            .await?
            .is_some()
    );

    let retired = || {
        sqlx::query_scalar::<_, Uuid>(
            "SELECT file_id FROM retired_attachments WHERE owner_id=$1 ORDER BY file_id",
        )
        .bind(owner)
        .fetch_all(&pool)
    };
    first.file = Some(replacement);
    first.version = 2;
    assert!(
        records
            .push(owner, &[account], &[first], None, None)
            .await?
            .is_some()
    );
    assert!(retired().await?.is_empty());

    second.file = None;
    second.removed = true;
    second.version = 2;
    assert!(
        records
            .push(owner, &[account], &[second], None, None)
            .await?
            .is_some()
    );
    assert_eq!(retired().await?, [old]);
    let stored: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM sealed_files WHERE owner_id=$1 ORDER BY id")
            .bind(owner)
            .fetch_all(&pool)
            .await?;
    assert_eq!(
        stored
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>(),
        [replacement, staged].into_iter().collect()
    );
    Ok(())
}
