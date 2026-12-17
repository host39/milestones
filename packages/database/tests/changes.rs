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

        query(EDIT).bind($owner).execute(&$pool).await?;
        assert_eq!($changes.cursor($owner).await?, 2 * count);
        query("UPDATE records SET revision = revision + 1, deleted_at = 0 WHERE owner_id = $1")
            .bind($owner)
            .execute(&$pool)
            .await?;
        assert_eq!($changes.cursor($owner).await?, 3 * count);
        assert_eq!($changes.cursor($other).await?, 0);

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
    for tx in [&mut first, &mut second] {
        query(INSERT)
            .bind(other)
            .bind(Uuid::now_v7())
            .bind("goal")
            .execute(&mut **tx)
            .await?;
    }
    let before = query_scalar::<_, i64>("SELECT revision FROM owner_changes WHERE owner_id = $1")
        .bind(other)
        .fetch_optional(&mut *second)
        .await?;
    assert_eq!(before, None);
    second.commit().await?;
    assert_eq!(changes.cursor(other).await?, 1);
    first.commit().await?;
    assert_eq!(changes.cursor(other).await?, 2);
    assert_eq!(changes.cursor(owner).await?, i64::MAX);
    Ok(())
}
