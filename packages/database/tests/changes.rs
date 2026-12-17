mod common;

use milestones_core::ChangeRepository;
use milestones_database::operations::migrate::SQLITE_MIGRATOR;
use milestones_database::repositories::{PgChangeRepository, SqliteChangeRepository};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::{PgPool, query, query_scalar};
use uuid::Uuid;

use crate::common::{TestResult, owners};

const INSERT: &str = "INSERT INTO records (owner_id, id, kind, created_at, updated_at)
                      VALUES ($1, $2, $3, 0, 0)";
const EDIT: &str = "UPDATE records SET revision = revision + 1 WHERE owner_id = $1";
const KINDS: [&str; 10] = [
    "goal",
    "project",
    "project_view",
    "project_field",
    "task",
    "subtask",
    "label",
    "label_assignment",
    "dependency",
    "attachment",
];

// Every repository writes this shared record header. Hold the timestamps
// constant across commits and update several records in one statement.
macro_rules! lifecycle {
    ($pool:ident, $changes:ident, $owner:ident, $other:ident) => {{
        assert_eq!($changes.cursor($owner).await?, 0);
        for (after, limit) in [(-1, 1), (0, 0), (0, 1001)] {
            assert!($changes.page($owner, after, limit).await.is_err());
        }
        let mut tx = $pool.begin().await?;
        for kind in KINDS {
            query(INSERT)
                .bind($owner)
                .bind(Uuid::now_v7())
                .bind(kind)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        let count = KINDS.len() as i64;
        assert_eq!($changes.cursor($owner).await?, count);
        assert_eq!($changes.cursor($other).await?, 0);

        let first = $changes.page($owner, 0, 3).await?;
        assert_eq!(first.cursor, 3);
        assert!(first.more);
        assert_eq!(first.items.len(), 3);
        for (item, kind) in first.items.iter().zip(KINDS) {
            assert_eq!(item.kind, kind);
            assert_eq!(item.record.owner(), $owner);
            assert_eq!(item.record.revision(), 1);
            assert!(!item.record.is_deleted());
        }
        let next = $changes.page($owner, first.cursor, 7).await?;
        assert!(!next.more);
        assert_eq!(next.items.len(), 7);
        assert_eq!(next.items[0].seq, 4);
        assert_eq!(next.cursor, count);

        query("UPDATE records SET revision = revision WHERE owner_id = $1")
            .bind($owner)
            .execute(&$pool)
            .await?;
        query("UPDATE records SET revision = revision + 1 WHERE owner_id = $1 AND revision = 2")
            .bind($owner)
            .execute(&$pool)
            .await?;
        let mut tx = $pool.begin().await?;
        query(EDIT).bind($owner).execute(&mut *tx).await?;
        query(INSERT)
            .bind($other)
            .bind(Uuid::now_v7())
            .bind("goal")
            .execute(&mut *tx)
            .await?;
        tx.rollback().await?;
        assert_eq!($changes.cursor($owner).await?, count);
        assert_eq!($changes.cursor($other).await?, 0);

        assert_eq!($changes.page($owner, 0, 3).await?, first);
        assert!($changes.page($other, 0, 1000).await?.items.is_empty());

        query(EDIT).bind($owner).execute(&$pool).await?;
        // Every earlier position was superseded, including unseen rows.
        let moved = $changes.page($owner, first.cursor, 1000).await?;
        assert_eq!(moved.cursor, 2 * count);
        assert_eq!(moved.items.len(), KINDS.len());
        assert!(
            moved
                .items
                .iter()
                .all(|item| item.seq > count && item.record.revision() == 2)
        );
        assert_eq!($changes.cursor($owner).await?, 2 * count);
        query("UPDATE records SET revision = revision + 1, deleted_at = 0 WHERE owner_id = $1")
            .bind($owner)
            .execute(&$pool)
            .await?;
        assert_eq!($changes.cursor($owner).await?, 3 * count);
        assert_eq!($changes.cursor($other).await?, 0);

        let deleted = $changes.page($owner, moved.cursor, 1000).await?;
        assert_eq!(deleted.items.len(), KINDS.len());
        assert_eq!(deleted.cursor, 3 * count);
        assert!(!deleted.more);
        assert!(
            deleted
                .items
                .iter()
                .all(|item| item.record.is_deleted() && item.record.revision() == 3)
        );
        let empty = $changes.page($owner, deleted.cursor, 1).await?;
        assert_eq!(empty.cursor, deleted.cursor);
        assert!(empty.items.is_empty() && !empty.more);

        // Exhaustion must abort the mutation, never wrap, saturate or round.
        query("UPDATE owner_changes SET revision = $1 WHERE owner_id = $2")
            .bind(i64::MAX)
            .bind($owner)
            .execute(&$pool)
            .await?;
        let failed = query(INSERT)
            .bind($owner)
            .bind(Uuid::now_v7())
            .bind("goal")
            .execute(&$pool)
            .await;
        assert!(failed.is_err());
        assert_eq!($changes.cursor($owner).await?, i64::MAX);
        let remaining = query_scalar::<_, i64>("SELECT COUNT(*) FROM records WHERE owner_id = $1")
            .bind($owner)
            .fetch_one(&$pool)
            .await?;
        assert_eq!(remaining, count);
        assert_eq!($changes.page($owner, 0, 1000).await?, deleted);
    }};
}

#[tokio::test]
async fn sqlite_committed_changes() -> TestResult {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .in_memory(true)
                .foreign_keys(true),
        )
        .await?;
    SQLITE_MIGRATOR.run(&pool).await?;
    let changes = SqliteChangeRepository::new(pool.clone());
    let (owner, other) = (Uuid::from_u128(1), Uuid::from_u128(2));
    lifecycle!(pool, changes, owner, other);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn postgres_committed_changes(pool: PgPool) -> TestResult {
    let (owner, other) = owners(&pool).await?;
    let changes = PgChangeRepository::new(pool.clone());
    lifecycle!(pool, changes, owner, other);

    // Two independent writers can finish their record writes before either
    // commits. A cursor lock taken during the first write would block the second.
    let mut first = pool.begin().await?;
    let mut second = pool.begin().await?;
    query("SET LOCAL lock_timeout = '2s'")
        .execute(&mut *second)
        .await?;
    let ids = [Uuid::now_v7(), Uuid::now_v7()];
    for (tx, id) in [&mut first, &mut second].into_iter().zip(ids) {
        query(INSERT)
            .bind(other)
            .bind(id)
            .bind("goal")
            .execute(&mut **tx)
            .await?;
    }
    let before = query_scalar::<_, i64>("SELECT revision FROM owner_changes WHERE owner_id = $1")
        .bind(other)
        .fetch_optional(&mut *second)
        .await?;
    assert_eq!(before, None);
    assert!(changes.page(other, 0, 1).await?.items.is_empty());
    second.commit().await?;
    assert_eq!(changes.cursor(other).await?, 1);
    let visible = changes.page(other, 0, 1).await?;
    assert_eq!(visible.items[0].record.id(), ids[1]);
    assert_eq!(visible.cursor, 1);
    assert!(!visible.more);
    first.commit().await?;
    let next = changes.page(other, visible.cursor, 1).await?;
    assert_eq!(next.items[0].record.id(), ids[0]);
    assert_eq!(next.cursor, 2);
    assert!(!next.more);
    assert_eq!(changes.cursor(other).await?, 2);
    assert_eq!(changes.cursor(owner).await?, i64::MAX);
    Ok(())
}
