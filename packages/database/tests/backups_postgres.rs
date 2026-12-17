mod common;

use std::sync::Arc;

use jiff::Timestamp;
use milestones_core::{BackupEvent, ChangeRepository, Edit, Goal, GoalService, MergeDraft, Record};
use milestones_database::repositories::{
    PgBackupRepository, PgChangeRepository, PgGoalRepository, PreparedMerge,
};
use sqlx::PgPool;
use uuid::Uuid;

use crate::common::{TestResult, owners};

fn plan(owner: Uuid, ids: &[Uuid]) -> PreparedMerge {
    let mut draft = MergeDraft::default();
    for &id in ids {
        let at = Timestamp::from_microsecond(1).unwrap();
        let record = Record::new(owner, Some(id), at).unwrap();
        draft.goals.push(Goal::new(record, "Calendar").unwrap());
        draft.history.push(BackupEvent {
            id,
            kind: "goal",
            at,
            revision: 1,
            changes: vec!["title", "description", "icon", "color", "sortOrder"],
        });
    }
    draft.validate(owner).expect("complete graph").into()
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn occupied_id_rolls_back_earlier_batches_across_owners(pool: PgPool) -> TestResult {
    let (owner, other) = owners(&pool).await?;
    let repo = PgBackupRepository::new(pool.clone());
    let changes = PgChangeRepository::new(pool.clone());
    let mut ids = (0..300).map(|_| Uuid::now_v7()).collect::<Vec<_>>();
    ids.sort_unstable();
    let last = *ids.last().unwrap();
    assert!(repo.merge(&plan(other, &[last])).await?);
    assert!(!repo.merge(&plan(owner, &ids)).await?);
    assert!(!repo.merge(&plan(other, &ids)).await?);
    assert_eq!(changes.cursor(owner).await?, 0);
    assert_eq!(changes.cursor(other).await?, 1);
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM records")
        .fetch_one(&pool)
        .await?;
    assert_eq!(count, 1);
    assert!(repo.merge(&plan(owner, &ids[..299])).await?);
    assert_eq!(changes.cursor(owner).await?, 299);
    GoalService::new(Arc::new(PgGoalRepository::new(pool.clone())))
        .delete(Edit {
            owner: other,
            id: last,
            expected_revision: 1,
            at: Timestamp::from_microsecond(2)?,
        })
        .await?;
    assert!(!repo.merge(&plan(owner, &[last])).await?);
    assert_eq!(changes.cursor(owner).await?, 299);
    assert_eq!(changes.cursor(other).await?, 2);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn deferred_cursor_failure_rolls_back_planning_history_and_search(
    pool: PgPool,
) -> TestResult {
    let (owner, _) = owners(&pool).await?;
    let repo = PgBackupRepository::new(pool.clone());
    let changes = PgChangeRepository::new(pool.clone());
    sqlx::query("INSERT INTO owner_changes (owner_id, revision) VALUES ($1,$2)")
        .bind(owner)
        .bind(i64::MAX - 1)
        .execute(&pool)
        .await?;
    assert!(
        repo.merge(&plan(owner, &[Uuid::now_v7(), Uuid::now_v7()]))
            .await
            .is_err()
    );
    assert_eq!(changes.cursor(owner).await?, i64::MAX - 1);
    let empty: bool = sqlx::query_scalar(
        "SELECT NOT EXISTS (SELECT FROM records WHERE owner_id=$1)
            AND NOT EXISTS (SELECT FROM goals WHERE owner_id=$1)
            AND NOT EXISTS (SELECT FROM record_activity WHERE owner_id=$1)
            AND NOT EXISTS (SELECT FROM search_documents WHERE owner_id=$1)",
    )
    .bind(owner)
    .fetch_one(&pool)
    .await?;
    assert!(empty);
    Ok(())
}
