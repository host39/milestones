mod common;

use milestones_core::domains::taskies::{Fields, Kind, MAX_PULL, TaskiesRepository};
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

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn taskies_reference_writes_keep_exact_sequences_and_native_data(pool: PgPool) -> TestResult {
    use milestones_core::domains::taskies::{ReferencePush, Rejected};
    use sqlx::types::JsonValue;

    let (owner, other) = owners(&pool).await?;
    let project = record(&pool, owner, "project").await?;
    query("INSERT INTO projects (owner_id, id, title) VALUES ($1, $2, 'Project')")
        .bind(owner)
        .bind(project)
        .execute(&pool)
        .await?;
    let task = record(&pool, owner, "task").await?;
    query(
        "INSERT INTO work_items (owner_id, id, project_id, kind, title, title_key, estimate_points)
           VALUES ($1, $2, $3, 'task', 'Follow up', 'follow up', 5)",
    )
    .bind(owner)
    .bind(task)
    .bind(project)
    .execute(&pool)
    .await?;
    query("INSERT INTO work_links (owner_id, project_id, work_id, kind, position, app, server, remote_id)
           VALUES ($1, $2, $3, 'task', 0, 'habits', 'https://habits.example.com', 'walk')")
        .bind(owner).bind(project).bind(task).execute(&pool).await?;
    let repo = PgTaskiesPull::new(pool.clone());
    let initial = repo.pull(owner, 0).await?;
    let wire = initial.records.iter().find(|row| row.id == task).unwrap();
    let mut data = wire.data().unwrap();
    let original = data.clone();
    let reference = JsonValue::Object(
        [
            ("app", "taskies"),
            ("server", "https://taskies.example.com"),
            ("id", "task-1"),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_owned(), JsonValue::from(value)))
        .collect(),
    );
    data["links"]
        .as_array_mut()
        .unwrap()
        .push(reference.clone());
    let revision = wire.sequence;
    let change = |base, data| ReferencePush {
        kind: "tasks".into(),
        id: task.to_string(),
        base: Some(base),
        data,
        completion_for: None,
    };

    let foreign = repo
        .push_references(other, 0, vec![change(revision, data.clone())], None)
        .await?;
    assert!(matches!(
        foreign.rejected.as_slice(),
        [Rejected::Invalid { .. }]
    ));
    assert!(foreign.accepted.is_empty() && foreign.page.records.is_empty());

    let mut unsupported = data.clone();
    unsupported["title"] = JsonValue::from("Overwrite native title");
    let invalid = repo
        .push_references(
            owner,
            initial.cursor,
            vec![change(revision, unsupported)],
            None,
        )
        .await?;
    assert!(matches!(
        invalid.rejected.as_slice(),
        [Rejected::Invalid { .. }]
    ));
    assert!(invalid.accepted.is_empty());

    let tombstones = (0..=MAX_PULL).map(|_| Uuid::now_v7()).collect::<Vec<_>>();
    query(
        "INSERT INTO records (owner_id, id, kind, created_at, updated_at, deleted_at)
           SELECT $1, id, 'label', 0, 1000, 1000 FROM unnest($2::uuid[]) id",
    )
    .bind(owner)
    .bind(&tombstones)
    .execute(&pool)
    .await?;
    let update = repo
        .push_references(owner, 0, vec![change(revision, data.clone())], None)
        .await?;
    assert!(update.rejected.is_empty());
    let [accepted] = update.accepted.as_slice() else {
        panic!("expected one reciprocal reference edit");
    };
    assert_eq!(accepted.id, task);
    assert!(update.page.more && accepted.sequence > update.page.cursor);
    assert!(update.page.records.iter().all(|row| row.id != task));

    let scoped = repo.pull_task(owner, 0, task).await?;
    assert_eq!(scoped.records.len(), 1);
    assert_eq!(scoped.records[0].id, task);
    assert!(repo.pull_task(other, 0, task).await?.records.is_empty());
    assert!(repo.pull_task(owner, 0, project).await?.records.is_empty());
    assert!(
        repo.push_references(
            owner,
            0,
            vec![change(accepted.sequence, original.clone())],
            Some(project)
        )
        .await
        .is_err()
    );

    let (title, estimate, total): (String, f64, i64) = sqlx::query_as(
        "SELECT w.title, w.estimate_points, count(l.*) FROM work_items w
          JOIN work_links l ON l.owner_id = w.owner_id AND l.work_id = w.id
          WHERE w.owner_id = $1 AND w.id = $2 GROUP BY w.title, w.estimate_points",
    )
    .bind(owner)
    .bind(task)
    .fetch_one(&pool)
    .await?;
    assert_eq!((title.as_str(), estimate, total), ("Follow up", 5.0, 2));

    let stale = repo
        .push_references(owner, accepted.sequence, vec![change(revision, data)], None)
        .await?;
    let [Rejected::Conflict(winner)] = stale.rejected.as_slice() else {
        panic!("stale write should return the winner");
    };
    assert_eq!(winner.sequence, accepted.sequence);
    assert_eq!(winner.data().unwrap()["links"][1], reference);
    assert!(stale.accepted.is_empty());

    // Removal preserves the unrelated Habits reference and assignment data.
    let unlinked = repo
        .push_references(
            owner,
            accepted.sequence,
            vec![change(accepted.sequence, original)],
            Some(task),
        )
        .await?;
    assert_eq!(unlinked.accepted.len(), 1);
    assert!(unlinked.page.records.is_empty());
    assert_eq!(unlinked.page.cursor, unlinked.accepted[0].sequence);

    query("UPDATE records SET revision=revision+1, deleted_at=updated_at WHERE id=$1")
        .bind(task)
        .execute(&pool)
        .await?;
    let removed = repo
        .push_references(
            owner,
            unlinked.page.cursor,
            vec![change(unlinked.page.cursor, JsonValue::Null)],
            Some(task),
        )
        .await?;
    let [Rejected::Conflict(tombstone)] = removed.rejected.as_slice() else {
        panic!("deleted work should return its tombstone");
    };
    assert!(tombstone.fields.is_none());
    assert!(removed.accepted.is_empty());
    assert!(
        removed
            .page
            .records
            .iter()
            .any(|row| row.id == task && row.fields.is_none())
    );
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn taskies_completion_uses_exact_base_and_native_status_activity(pool: PgPool) -> TestResult {
    use milestones_core::domains::taskies::{ReferencePush, Rejected};
    use milestones_core::{AppLink, LinkApp};
    use sqlx::types::JsonValue;

    let (owner, _) = owners(&pool).await?;
    let project = record(&pool, owner, "project").await?;
    query("INSERT INTO projects (owner_id, id, title) VALUES ($1, $2, 'Project')")
        .bind(owner)
        .bind(project)
        .execute(&pool)
        .await?;
    let task = record(&pool, owner, "task").await?;
    query("INSERT INTO work_items (owner_id, id, project_id, kind, title, title_key, estimate_points, status)
           VALUES ($1, $2, $3, 'task', 'Reserved title', 'reserved title', 8, 'in_progress')")
        .bind(owner).bind(task).bind(project).execute(&pool).await?;
    query("INSERT INTO work_links (owner_id, project_id, work_id, kind, position, app, server, remote_id)
           VALUES ($1, $2, $3, 'task', 0, 'taskies', 'https://taskies.example.com', 'task-42')")
        .bind(owner).bind(project).bind(task).execute(&pool).await?;
    let link = AppLink::new(
        LinkApp::Taskies,
        "https://taskies.example.com".into(),
        "task-42".into(),
    )?;
    let unrelated = AppLink::new(
        LinkApp::Taskies,
        "https://taskies.example.com".into(),
        "task-43".into(),
    )?;
    let repo = PgTaskiesPull::new(pool.clone());
    let initial = repo.pull_task(owner, 0, task).await?;
    let row = &initial.records[0];
    let mut done = row.data().unwrap();
    done["completedAt"] = JsonValue::from(42);
    let change = |base, data, reference: &AppLink| ReferencePush {
        kind: "tasks".into(),
        id: task.to_string(),
        base: Some(base),
        data,
        completion_for: Some(reference.clone()),
    };

    let unauthorized_reference = repo
        .push_references(
            owner,
            initial.cursor,
            vec![change(row.sequence, done.clone(), &unrelated)],
            Some(task),
        )
        .await?;
    assert!(matches!(
        unauthorized_reference.rejected.as_slice(),
        [Rejected::Invalid { .. }]
    ));
    let mut unrelated_patch = done.clone();
    unrelated_patch["title"] = JsonValue::from("Attempted overwrite");
    let invalid = repo
        .push_references(
            owner,
            initial.cursor,
            vec![change(row.sequence, unrelated_patch, &link)],
            Some(task),
        )
        .await?;
    assert!(matches!(
        invalid.rejected.as_slice(),
        [Rejected::Invalid { .. }]
    ));

    let reply = repo
        .push_references(
            owner,
            initial.cursor,
            vec![change(row.sequence, done.clone(), &link)],
            Some(task),
        )
        .await?;
    let [completed] = reply.accepted.as_slice() else {
        panic!("expected one completion");
    };
    let row_after = repo.pull_task(owner, 0, task).await?;
    let actual = &row_after.records[0];
    assert_eq!(completed.sequence, actual.sequence);
    let (title, estimate, status): (String, f64, String) = sqlx::query_as(
        "SELECT title, estimate_points, status FROM work_items WHERE owner_id = $1 AND id = $2",
    )
    .bind(owner)
    .bind(task)
    .fetch_one(&pool)
    .await?;
    assert_eq!(
        (title.as_str(), estimate, status.as_str()),
        ("Reserved title", 8.0, "done")
    );
    assert!(actual.data().unwrap()["completedAt"].as_i64().is_some());

    let duplicate = repo
        .push_references(
            owner,
            actual.sequence,
            vec![change(row.sequence, done, &link)],
            Some(task),
        )
        .await?;
    assert!(
        matches!(duplicate.rejected.as_slice(), [Rejected::Conflict(current)] if current.sequence == actual.sequence)
    );
    assert!(duplicate.accepted.is_empty());

    let mut open = actual.data().unwrap();
    open["completedAt"] = JsonValue::Null;
    let reopened = repo
        .push_references(
            owner,
            actual.sequence,
            vec![change(actual.sequence, open, &link)],
            Some(task),
        )
        .await?;
    assert_eq!(reopened.accepted.len(), 1);
    let status: String =
        sqlx::query_scalar("SELECT status FROM work_items WHERE owner_id = $1 AND id = $2")
            .bind(owner)
            .bind(task)
            .fetch_one(&pool)
            .await?;
    assert_eq!(status, "todo");
    let status_changes: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM record_activity WHERE owner_id = $1 AND record_id = $2 AND status",
    )
    .bind(owner)
    .bind(task)
    .fetch_one(&pool)
    .await?;
    assert_eq!(status_changes, 2);
    Ok(())
}
