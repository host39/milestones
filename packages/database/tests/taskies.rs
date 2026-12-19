mod common;

use milestones_core::domains::taskies::{Fields, Kind, MAX_PULL, PullRepository};
use milestones_database::repositories::PgTaskiesPull;
use sqlx::{PgPool, query};
use uuid::Uuid;

use crate::common::{TestResult, owners};

async fn record(pool: &PgPool, owner: Uuid, kind: &str) -> Result<Uuid, sqlx::Error> {
    let id = Uuid::now_v7();
    query("INSERT INTO records (owner_id, id, kind, created_at, updated_at) VALUES ($1, $2, $3, 1000, 1000)")
        .bind(owner).bind(id).bind(kind).execute(pool).await?;
    Ok(id)
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn taskies_pull_pages_only_owner_records_and_tracks_assignment_changes(
    pool: PgPool,
) -> TestResult {
    let (owner, other) = owners(&pool).await?;
    let project = record(&pool, owner, "project").await?;
    query("INSERT INTO projects (owner_id, id, title) VALUES ($1, $2, 'Owner project')")
        .bind(owner)
        .bind(project)
        .execute(&pool)
        .await?;
    record(&pool, other, "goal").await?;
    record(&pool, owner, "goal").await?;
    let task = record(&pool, owner, "task").await?;
    query("INSERT INTO work_items (owner_id, id, project_id, kind, title, title_key, status, due_date)
           VALUES ($1, $2, $3, 'task', 'Follow up', 'follow up', 'done', DATE '2026-02-03')")
        .bind(owner).bind(task).bind(project).execute(&pool).await?;
    let label = record(&pool, owner, "label").await?;
    query("INSERT INTO labels (owner_id, id, name, color) VALUES ($1, $2, 'Important', 1)")
        .bind(owner)
        .bind(label)
        .execute(&pool)
        .await?;
    let foreign_label = record(&pool, other, "label").await?;
    query("INSERT INTO labels (owner_id, id, name, color) VALUES ($1, $2, 'Other', 1)")
        .bind(other)
        .bind(foreign_label)
        .execute(&pool)
        .await?;
    let pull = PgTaskiesPull::new(pool.clone());

    let first = pull.pull(owner, 0).await?;
    assert_eq!(
        first.records.iter().map(|r| r.id).collect::<Vec<_>>(),
        [project, task, label]
    );
    assert!(!first.more);
    assert_eq!(pull.pull(other, 0).await?.records[0].id, foreign_label);
    let assignment = record(&pool, owner, "label_assignment").await?;
    query(
        "INSERT INTO label_assignments (owner_id, id, project_id, work_id, label_id, work_kind)
           VALUES ($1, $2, $3, $4, $5, 'task')",
    )
    .bind(owner)
    .bind(assignment)
    .bind(project)
    .bind(task)
    .bind(label)
    .execute(&pool)
    .await?;
    let page = pull.pull(owner, first.cursor).await?;
    assert_eq!(page.records.len(), 1);
    assert_eq!(page.records[0].id, task);
    let Some(Fields::Task {
        labels,
        due,
        completed_at,
        ..
    }) = &page.records[0].fields
    else {
        panic!("expected a task projection");
    };
    assert_eq!(labels, &[label]);
    assert_eq!(due.as_deref(), Some("2026-02-03"));
    assert_eq!(*completed_at, Some(1));

    let tombstones = (0..=MAX_PULL).map(|_| Uuid::now_v7()).collect::<Vec<_>>();
    query(
        "INSERT INTO records (owner_id, id, kind, created_at, updated_at, deleted_at)
           SELECT $1, id, 'label', 0, 1000, 1000 FROM unnest($2::uuid[]) id",
    )
    .bind(owner)
    .bind(&tombstones)
    .execute(&pool)
    .await?;
    let next = pull.pull(owner, page.cursor).await?;
    assert!(next.more);
    assert_eq!(next.records.len(), MAX_PULL as usize);
    assert!(
        next.records
            .iter()
            .all(|r| r.kind == Kind::Label && r.fields.is_none())
    );
    assert!(
        next.records
            .windows(2)
            .all(|pair| pair[0].sequence < pair[1].sequence)
    );
    let last = pull.pull(owner, next.cursor).await?;
    assert!(!last.more);
    assert_eq!(last.records.len(), 1);
    assert!(last.records[0].sequence > next.cursor);
    assert!(pull.pull(owner, last.cursor).await?.records.is_empty());
    Ok(())
}
