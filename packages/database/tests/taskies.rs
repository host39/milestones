mod common;

use milestones_core::domains::taskies::{
    Fields, Kind, MAX_PULL, TaskiesDetails, TaskiesRepository,
};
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
async fn taskies_project_preview_is_owner_scoped_and_preserves_subtasks(
    pool: PgPool,
) -> TestResult {
    let (owner, other) = owners(&pool).await?;
    let selected = record(&pool, owner, "project").await?;
    let unrelated = record(&pool, owner, "project").await?;
    let foreign = record(&pool, other, "project").await?;
    for (account, project) in [(owner, selected), (owner, unrelated), (other, foreign)] {
        query("INSERT INTO projects (owner_id, id, title) VALUES ($1, $2, 'Preview project')")
            .bind(account)
            .bind(project)
            .execute(&pool)
            .await?;
    }
    let task = record(&pool, owner, "task").await?;
    let subtask = record(&pool, owner, "subtask").await?;
    let outside = record(&pool, owner, "task").await?;
    for (id, project, kind, parent) in [
        (task, selected, "task", None),
        (subtask, selected, "subtask", Some(task)),
        (outside, unrelated, "task", None),
    ] {
        query(
            "INSERT INTO work_items (owner_id, id, project_id, kind, parent_id, title, title_key)
             VALUES ($1, $2, $3, $4, $5, 'Preview task', 'preview task')",
        )
        .bind(owner)
        .bind(id)
        .bind(project)
        .bind(kind)
        .bind(parent)
        .execute(&pool)
        .await?;
    }
    let repo = PgTaskiesPull::new(pool.clone());
    let preview = repo.pull_project(owner, 0, selected, None).await?;
    assert_eq!(
        preview
            .records
            .iter()
            .map(|record| record.id)
            .collect::<Vec<_>>(),
        [selected, task, subtask]
    );
    assert!(matches!(
        preview.records[2].fields,
        Some(Fields::Task { project, parent: Some(parent), .. })
            if project == selected && parent == task
    ));
    let one = repo.pull_project(owner, 0, selected, Some(subtask)).await?;
    assert_eq!(one.records.len(), 1);
    assert_eq!(one.records[0].id, subtask);
    let outside = repo.pull_project(owner, 0, selected, Some(outside)).await?;
    assert!(outside.records.is_empty());
    assert!(!preview.more);
    let next = repo
        .pull_project(owner, preview.cursor, selected, None)
        .await?;
    assert!(next.records.is_empty());
    assert_eq!(next.cursor, preview.cursor);
    assert!(repo.pull_project(owner, 0, foreign, None).await.is_err());
    assert!(repo.pull_project(other, 0, selected, None).await.is_err());

    query("UPDATE projects SET archived = true WHERE owner_id = $1 AND id = $2")
        .bind(owner)
        .bind(selected)
        .execute(&pool)
        .await?;
    assert!(repo.pull_project(owner, 0, selected, None).await.is_err());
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
        notes_for: None,
        title_for: None,
        planning_for: None,
        deletion_for: None,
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
    let last = repo.last_changes(owner, task, 2).await?;
    assert_eq!(last.len(), 1);
    assert_eq!(last[0].1, "task-1");
    assert!(repo.last_changes(other, task, 2).await?.is_empty());
    assert!(repo.last_changes(owner, task, 1).await?.is_empty());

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
    assert_eq!(repo.last_changes(owner, task, 2).await?, last);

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
    assert!(repo.last_changes(owner, task, 3).await?.is_empty());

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
        notes_for: None,
        title_for: None,
        planning_for: None,
        deletion_for: None,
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
    let last = repo.last_changes(owner, task, 2).await?;
    assert_eq!(last.len(), 1);
    assert_eq!(last[0].1, "task-42");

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
    assert_eq!(repo.last_changes(owner, task, 2).await?, last);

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
        "SELECT count(*) FROM record_activity WHERE owner_id = $1 AND record_id = $2 AND status AND source = 'taskies'",
    )
    .bind(owner)
    .bind(task)
    .fetch_one(&pool)
    .await?;
    assert_eq!(status_changes, 2);
    assert_eq!(repo.last_changes(owner, task, 3).await?.len(), 1);
    let child = record(&pool, owner, "subtask").await?;
    query(
        "INSERT INTO work_items (owner_id, id, project_id, kind, parent_id, title, title_key)
         VALUES ($1, $2, $3, 'subtask', $4, 'Child', 'child')",
    )
    .bind(owner)
    .bind(child)
    .bind(project)
    .bind(task)
    .execute(&pool)
    .await?;
    let latest = repo.pull_task(owner, 0, task).await?;
    let row = &latest.records[0];
    let mut again = row.data().unwrap();
    again["completedAt"] = JsonValue::from(42);
    assert!(
        repo.push_references(
            owner,
            row.sequence,
            vec![change(row.sequence, again, &link)],
            Some(task),
        )
        .await
        .is_err()
    );
    assert_eq!(
        repo.pull_task(owner, 0, task).await?.records[0].sequence,
        row.sequence
    );
    assert!(
        repo.pull_task(owner, 0, child).await?.records[0]
            .data()
            .unwrap()["completedAt"]
            .is_null()
    );

    query(
        "INSERT INTO work_links (owner_id, project_id, work_id, kind, position, app, server, remote_id)
         VALUES ($1, $2, $3, 'task', 1, 'habits', 'https://habits.example.com', 'habit-42')",
    )
    .bind(owner)
    .bind(project)
    .bind(task)
    .execute(&pool)
    .await?;
    let latest = repo.pull_task(owner, 0, task).await?;
    let row = &latest.records[0];
    let mut habit_done = row.data().unwrap();
    habit_done["completedAt"] = JsonValue::from(42);
    let response = repo
        .push_references(
            owner,
            row.sequence,
            vec![change(row.sequence, habit_done, &link)],
            Some(task),
        )
        .await?;
    assert!(matches!(
        response.rejected.as_slice(),
        [Rejected::Invalid { .. }]
    ));
    assert_eq!(repo.last_changes(owner, task, 3).await?.len(), 1);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn taskies_recurrence_keeps_one_correctable_summary(pool: PgPool) -> TestResult {
    use milestones_core::domains::taskies::{ReferencePush, Rejected};
    use milestones_core::{AppLink, LinkApp};
    use serde_json::json;

    let (owner, other) = owners(&pool).await?;
    let project = record(&pool, owner, "project").await?;
    query("INSERT INTO projects (owner_id, id, title) VALUES ($1, $2, 'Physical Health')")
        .bind(owner)
        .bind(project)
        .execute(&pool)
        .await?;
    let task = record(&pool, owner, "task").await?;
    query(
        "INSERT INTO work_items (owner_id, id, project_id, kind, title, title_key)
           VALUES ($1, $2, $3, 'task', 'Exercise', 'exercise')",
    )
    .bind(owner)
    .bind(task)
    .bind(project)
    .execute(&pool)
    .await?;
    query("INSERT INTO work_links (owner_id, project_id, work_id, kind, position, app, server, remote_id)
           VALUES ($1, $2, $3, 'task', 0, 'taskies', 'https://taskies.example.com', 'exercise')")
        .bind(owner).bind(project).bind(task).execute(&pool).await?;
    let link = AppLink::new(
        LinkApp::Taskies,
        "https://taskies.example.com".into(),
        "exercise".into(),
    )?;
    let repo = PgTaskiesPull::new(pool.clone());
    let initial = repo.pull_task(owner, 0, task).await?;
    let row = &initial.records[0];
    let receipt = Uuid::now_v7();
    let change = |row: &milestones_core::domains::taskies::PullRecord, version, total| {
        let mut data = row.data().expect("current projection");
        data["recurrenceSummary"] = json!({
          "id": receipt, "version": version, "total": total,
          "lastCompletedAt": (total == 1).then_some(123),
          "nextOccurrence": if total == 1 { "2026-12-21" } else { "2026-12-20" },
        });
        ReferencePush {
            kind: "tasks".into(),
            id: task.to_string(),
            base: Some(row.sequence),
            data,
            completion_for: Some(link.clone()),
            notes_for: None,
            title_for: None,
            planning_for: None,
            deletion_for: None,
        }
    };
    let first = repo
        .push_references(owner, 0, vec![change(row, 1, 1)], Some(task))
        .await?;
    assert_eq!(first.accepted.len(), 1);
    let seq = first.accepted[0].sequence;
    assert!(seq > row.sequence);
    let current = repo.pull_task(owner, 0, task).await?;
    let current = &current.records[0];
    let last = repo.last_changes(owner, task, 2).await?;
    assert_eq!(last.len(), 1);
    let duplicate = repo
        .push_references(owner, 0, vec![change(current, 1, 1)], Some(task))
        .await?;
    assert_eq!(duplicate.accepted[0].sequence, seq);
    assert_eq!(repo.last_changes(owner, task, 2).await?, last);
    let stale = repo
        .push_references(owner, 0, vec![change(row, 2, 0)], Some(task))
        .await?;
    assert!(matches!(stale.rejected.as_slice(), [Rejected::Conflict(_)]));
    let correction = repo
        .push_references(owner, 0, vec![change(current, 2, 0)], Some(task))
        .await?;
    assert!(correction.accepted[0].sequence > seq);
    let history = sqlx::query_as::<_, (i64, bool, String)>(
        "SELECT revision, links, source FROM record_activity
         WHERE owner_id = $1 AND record_id = $2 ORDER BY revision",
    )
    .bind(owner)
    .bind(task)
    .fetch_all(&pool)
    .await?;
    assert_eq!(
        history,
        [(2, true, "taskies".into()), (3, true, "taskies".into())]
    );
    assert_eq!(repo.last_changes(owner, task, 3).await?.len(), 1);
    let summaries = repo.recurrence_summaries(owner, task).await?;
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].2.total, 0);
    assert_eq!(summaries[0].2.version, 2);
    assert!(repo.recurrence_summaries(other, task).await?.is_empty());

    query("INSERT INTO work_links (owner_id, project_id, work_id, kind, position, app, server, remote_id)
           VALUES ($1, $2, $3, 'task', 1, 'habits', 'https://habits.example.com', 'exercise')")
        .bind(owner).bind(project).bind(task).execute(&pool).await?;
    assert!(repo.recurrence_summaries(owner, task).await?.is_empty());
    let with_habits = repo.pull_task(owner, 0, task).await?;
    let protected = repo
        .push_references(
            owner,
            0,
            vec![change(&with_habits.records[0], 3, 1)],
            Some(task),
        )
        .await?;
    assert!(matches!(
        protected.rejected.as_slice(),
        [Rejected::Invalid { .. }]
    ));
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn taskies_paired_title_keeps_other_milestones_fields(pool: PgPool) -> TestResult {
    use milestones_core::domains::taskies::{ReferencePush, Rejected};
    use milestones_core::{AppLink, LinkApp};
    use serde_json::json;

    let (owner, other) = owners(&pool).await?;
    let project = record(&pool, owner, "project").await?;
    query("INSERT INTO projects (owner_id, id, title) VALUES ($1, $2, 'Physical Health')")
        .bind(owner)
        .bind(project)
        .execute(&pool)
        .await?;
    let task = record(&pool, owner, "task").await?;
    query("INSERT INTO work_items (owner_id, id, project_id, kind, title, title_key, description, estimate_points)
           VALUES ($1, $2, $3, 'task', 'Exercise', 'exercise', 'Keep **Markdown**', 8)")
        .bind(owner).bind(task).bind(project).execute(&pool).await?;
    query("INSERT INTO work_links (owner_id, project_id, work_id, kind, position, app, server, remote_id)
           VALUES ($1, $2, $3, 'task', 0, 'taskies', 'https://taskies.example.com', 'exercise')")
        .bind(owner).bind(project).bind(task).execute(&pool).await?;
    let repo = PgTaskiesPull::new(pool.clone());
    let first = repo.pull_task(owner, 0, task).await?;
    let row = &first.records[0];
    let change = |id: &str, notes: bool| {
        let mut data = row.data().expect("task");
        data["title"] = json!("Cycle");
        if notes {
            data["notes"] = json!("Overwrite");
        }
        ReferencePush {
            kind: "tasks".to_owned(),
            id: task.to_string(),
            base: Some(row.sequence),
            data,
            completion_for: None,
            planning_for: None,
            deletion_for: None,
            notes_for: None,
            title_for: Some(
                AppLink::new(
                    LinkApp::Taskies,
                    "https://taskies.example.com".into(),
                    id.into(),
                )
                .expect("link"),
            ),
        }
    };
    for (actor, id, notes) in [
        (other, "exercise", false),
        (owner, "other", false),
        (owner, "exercise", true),
    ] {
        let denied = repo
            .push_references(actor, 0, vec![change(id, notes)], Some(task))
            .await?;
        assert!(matches!(
            denied.rejected.as_slice(),
            [Rejected::Invalid { .. }]
        ));
    }
    let accepted = repo
        .push_references(owner, 0, vec![change("exercise", false)], Some(task))
        .await?;
    assert_eq!(accepted.accepted.len(), 1);
    let stale = repo
        .push_references(owner, 0, vec![change("exercise", false)], Some(task))
        .await?;
    assert!(matches!(stale.rejected.as_slice(), [Rejected::Conflict(_)]));
    let fields = sqlx::query_as::<_, (String, String, f64)>("SELECT title, description, estimate_points FROM work_items WHERE owner_id = $1 AND id = $2")
        .bind(owner).bind(task).fetch_one(&pool).await?;
    assert_eq!(fields, ("Cycle".into(), "Keep **Markdown**".into(), 8.0));
    let last = repo.last_changes(owner, task, 2).await?;
    assert_eq!(last.len(), 1);
    use milestones_core::{Edit, WorkParent, WorkRepository};
    let parent = WorkParent::Project(project);
    let work = milestones_database::repositories::PgWorkRepository::new(pool.clone());
    let mut item = work.get(owner, parent, task).await?.expect("paired task");
    let edit = Edit {
        owner,
        actor: owner,
        id: task,
        expected_revision: item.record().revision(),
        at: jiff::Timestamp::from_microsecond(item.record().updated_at().as_microsecond() + 1)?,
    };
    let mut fields = item.fields().clone();
    fields.title = "Manual title".into();
    item.update(edit, fields, item.status())?;
    work.save(parent, edit, &item).await?;
    assert_eq!(repo.last_changes(owner, task, 3).await?, last);
    let history = sqlx::query_as::<_, (i64, Option<String>)>(
        "SELECT revision, source FROM record_activity WHERE owner_id = $1 AND record_id = $2 AND title ORDER BY revision",
    ).bind(owner).bind(task).fetch_all(&pool).await?;
    assert_eq!(history, [(2, Some("taskies".into())), (3, None)]);
    let projection = repo.pull_task(owner, 0, task).await?;
    let row = &projection.records[0];
    let mut notes = row.data().expect("task");
    let raw = "  **Cycle**\r\n\r\n- café 🚲\n  ";
    notes["notes"] = json!(raw);
    let note_change = |data| ReferencePush {
        kind: "tasks".into(),
        id: task.to_string(),
        base: Some(row.sequence),
        data,
        completion_for: None,
        title_for: None,
        notes_for: Some(
            AppLink::new(
                LinkApp::Taskies,
                "https://taskies.example.com".into(),
                "exercise".into(),
            )
            .expect("link"),
        ),
        planning_for: None,
        deletion_for: None,
    };
    let mut mixed = notes.clone();
    mixed["title"] = json!("Unsafe edit");
    let mut oversized = notes.clone();
    oversized["notes"] = json!("🚲".repeat(5_001));
    for denied in [mixed, oversized] {
        let response = repo
            .push_references(owner, 0, vec![note_change(denied)], Some(task))
            .await?;
        assert!(matches!(
            response.rejected.as_slice(),
            [Rejected::Invalid { .. }]
        ));
    }
    let response = repo
        .push_references(owner, 0, vec![note_change(notes.clone())], Some(task))
        .await?;
    assert_eq!(response.accepted.len(), 1);
    let changed = repo.pull_task(owner, 0, task).await?;
    let mut exact = changed.records[0].data().expect("task");
    exact["updatedAt"] = notes["updatedAt"].clone();
    assert_eq!(exact, notes);
    let replay = repo
        .push_references(owner, 0, vec![note_change(notes)], Some(task))
        .await?;
    assert!(matches!(
        replay.rejected.as_slice(),
        [Rejected::Conflict(_)]
    ));
    let history = sqlx::query_as::<_, (i64, Option<String>)>(
        "SELECT revision, source FROM record_activity WHERE owner_id = $1 AND record_id = $2 AND description ORDER BY revision",
    ).bind(owner).bind(task).fetch_all(&pool).await?;
    assert_eq!(history, [(4, Some("taskies".into()))]);
    assert_eq!(repo.last_changes(owner, task, 4).await?.len(), 1);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn taskies_paired_create_replays_only_the_original_live_task(pool: PgPool) -> TestResult {
    use jiff::Timestamp;
    use milestones_core::domains::taskies::PairedTaskCreate;
    use milestones_core::{AppLink, DomainError, Edit, LinkApp, WorkParent, WorkRepository};
    use milestones_database::repositories::PgWorkRepository;

    let (owner, other) = owners(&pool).await?;
    let project = record(&pool, owner, "project").await?;
    let other_project = record(&pool, owner, "project").await?;
    query(
        "INSERT INTO projects (owner_id, id, title) VALUES ($1, $2, 'Selected'), ($1, $3, 'Other')",
    )
    .bind(owner)
    .bind(project)
    .bind(other_project)
    .execute(&pool)
    .await?;
    let repo = PgTaskiesPull::new(pool.clone());
    let id = Uuid::now_v7();
    let reference = AppLink::new(
        LinkApp::Taskies,
        "https://taskies.example.org".into(),
        "exercise".into(),
    )?;
    let draft = || PairedTaskCreate {
        id,
        project,
        title: "Cycle".into(),
        reference: reference.clone(),
    };
    assert!(matches!(
        repo.create_task(other, draft()).await,
        Err(DomainError::EntityNotFound { .. })
    ));

    let (first, replay) = tokio::join!(
        repo.create_task(owner, draft()),
        repo.create_task(owner, draft())
    );
    let first = first?;
    let replay = replay?;
    assert_eq!(first.id, id);
    assert_eq!(first.sequence, replay.sequence);
    let task = repo.pull_task(owner, 0, id).await?;
    let Some(Fields::Task {
        title,
        links,
        parent,
        ..
    }) = &task.records[0].fields
    else {
        panic!("expected a live Milestones task");
    };
    assert_eq!(title, "Cycle");
    assert_eq!(links.as_slice(), std::slice::from_ref(&reference));
    assert!(parent.is_none());
    let history = sqlx::query_as::<_, (i64, String, Uuid, bool)>(
        "SELECT revision, source, user_id, links FROM record_activity WHERE owner_id = $1 AND record_id = $2",
    )
    .bind(owner).bind(id).fetch_all(&pool).await?;
    assert_eq!(history, [(1, "taskies".to_owned(), owner, true)]);
    assert_eq!(repo.last_changes(owner, id, 1).await?.len(), 1);
    let wrong = PairedTaskCreate {
        project: other_project,
        ..draft()
    };
    assert!(
        matches!(repo.create_task(owner, wrong).await, Err(DomainError::BusinessRule { rule_code, .. }) if rule_code == "PAIRED_CREATE_CONFLICT")
    );
    let occupied = record(&pool, owner, "label").await?;
    let unrelated = PairedTaskCreate {
        id: occupied,
        ..draft()
    };
    assert!(
        matches!(repo.create_task(owner, unrelated).await, Err(DomainError::BusinessRule { rule_code, .. }) if rule_code == "PAIRED_CREATE_CONFLICT")
    );

    let work = PgWorkRepository::new(pool);
    let (parent, mut task) = work.lookup(owner, id).await?.expect("created task");
    assert_eq!(parent, WorkParent::Project(project));
    let edit = Edit {
        owner,
        actor: owner,
        id,
        expected_revision: task.record().revision(),
        at: Timestamp::from_microsecond(Timestamp::now().as_microsecond())?,
    };
    task.delete(edit)?;
    work.save(parent, edit, &task).await?;
    assert!(
        matches!(repo.create_task(owner, draft()).await, Err(DomainError::BusinessRule { rule_code, .. }) if rule_code == "PAIRED_CREATE_CONFLICT")
    );
    let deleted = repo.pull_task(owner, 0, id).await?;
    assert!(deleted.records[0].fields.is_none());
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn taskies_paired_planning_only_changes_lossless_fields_on_the_exact_base(
    pool: PgPool,
) -> TestResult {
    use milestones_core::domains::taskies::{PlanningField, ReferencePush, Rejected};
    use milestones_core::{AppLink, LinkApp};
    use serde_json::json;

    let (owner, other) = owners(&pool).await?;
    let project = record(&pool, owner, "project").await?;
    query("INSERT INTO projects (owner_id, id, title) VALUES ($1, $2, 'Fitness')")
        .bind(owner)
        .bind(project)
        .execute(&pool)
        .await?;
    let task = record(&pool, owner, "task").await?;
    let low = record(&pool, owner, "task").await?;
    query("INSERT INTO work_items (owner_id, id, project_id, kind, title, title_key, description, priority, estimate_points)
           VALUES ($1, $2, $3, 'task', 'Cycle', 'cycle', 'Keep', 'high', 8),
                  ($1, $4, $3, 'task', 'Walk', 'walk', 'Keep', 'low', 3)")
        .bind(owner).bind(task).bind(project).bind(low).execute(&pool).await?;
    query("INSERT INTO work_links (owner_id, project_id, work_id, kind, position, app, server, remote_id)
           VALUES ($1, $2, $3, 'task', 0, 'taskies', 'https://tasks.example.org', 'exercise'),
                  ($1, $2, $4, 'task', 0, 'taskies', 'https://tasks.example.org', 'exercise')")
        .bind(owner).bind(project).bind(task).bind(low).execute(&pool).await?;
    let repo = PgTaskiesPull::new(pool.clone());
    let reference = AppLink::new(
        LinkApp::Taskies,
        "https://tasks.example.org".into(),
        "exercise".into(),
    )?;
    let change = |id: Uuid, base, data, field| ReferencePush {
        kind: "tasks".into(),
        id: id.to_string(),
        base: Some(base),
        data,
        notes_for: None,
        title_for: None,
        completion_for: None,
        planning_for: Some((reference.clone(), field)),
        deletion_for: None,
    };
    let initial = repo.pull_task(owner, 0, task).await?;
    let row = &initial.records[0];
    let mut desired = row.data().expect("task projection");
    desired["start"] = json!({"date": "2026-12-20", "time": null});
    desired["due"] = json!({"date": "2026-12-26", "time": null});
    let dated = repo
        .push_references(
            owner,
            0,
            vec![change(
                task,
                row.sequence,
                desired.clone(),
                PlanningField::Schedule,
            )],
            Some(task),
        )
        .await?;
    assert_eq!(dated.accepted.len(), 1);
    let stale = repo
        .push_references(
            owner,
            0,
            vec![change(task, row.sequence, desired, PlanningField::Schedule)],
            Some(task),
        )
        .await?;
    assert!(matches!(stale.rejected.as_slice(), [Rejected::Conflict(_)]));
    let current = repo.pull_task(owner, 0, task).await?;
    let row = &current.records[0];
    let snapshot = row.data().expect("dated task");
    let mut timed = snapshot.clone();
    timed["due"] = json!({"date": "2026-12-27", "time": "09:00:00"});
    let refused = repo
        .push_references(
            owner,
            0,
            vec![change(task, row.sequence, timed, PlanningField::Schedule)],
            Some(task),
        )
        .await?;
    assert!(matches!(
        refused.rejected.as_slice(),
        [Rejected::Invalid { .. }]
    ));
    let mut priority = snapshot.clone();
    priority["priority"] = json!(1);
    let mut unrelated = priority.clone();
    unrelated["notes"] = json!("Replace");
    let refused = repo
        .push_references(
            owner,
            0,
            vec![change(
                task,
                row.sequence,
                unrelated,
                PlanningField::Priority,
            )],
            Some(task),
        )
        .await?;
    assert!(matches!(
        refused.rejected.as_slice(),
        [Rejected::Invalid { .. }]
    ));
    let foreign = repo
        .push_references(
            other,
            0,
            vec![change(
                task,
                row.sequence,
                priority.clone(),
                PlanningField::Priority,
            )],
            Some(task),
        )
        .await?;
    assert!(foreign.accepted.is_empty());
    let changed = repo
        .push_references(
            owner,
            0,
            vec![change(
                task,
                row.sequence,
                priority,
                PlanningField::Priority,
            )],
            Some(task),
        )
        .await?;
    assert_eq!(changed.accepted.len(), 1);
    let data = repo.pull_task(owner, 0, task).await?.records[0]
        .data()
        .expect("changed task");
    assert_eq!(data["start"], snapshot["start"]);
    assert_eq!(data["due"], snapshot["due"]);
    assert_eq!(data["priority"], 1);
    assert_eq!(data["notes"], "Keep");
    let estimate = sqlx::query_scalar::<_, f64>(
        "SELECT estimate_points FROM work_items WHERE owner_id = $1 AND id = $2",
    )
    .bind(owner)
    .bind(task)
    .fetch_one(&pool)
    .await?;
    assert!((estimate - 8.0).abs() < f64::EPSILON);

    let original_low = repo.pull_task(owner, 0, low).await?;
    let row = &original_low.records[0];
    let mut priority = row.data().expect("low task");
    priority["priority"] = json!(2);
    let refused = repo
        .push_references(
            owner,
            0,
            vec![change(low, row.sequence, priority, PlanningField::Priority)],
            Some(low),
        )
        .await?;
    assert!(matches!(
        refused.rejected.as_slice(),
        [Rejected::Invalid { .. }]
    ));
    let sources = sqlx::query_scalar::<_, String>(
        "SELECT source FROM record_activity WHERE owner_id = $1 AND record_id = $2 ORDER BY revision",
    )
    .bind(owner).bind(task).fetch_all(&pool).await?;
    assert_eq!(sources, ["taskies", "taskies"]);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn taskies_paired_deletion_uses_leaf_proof_and_exact_revision_without_cascading(
    pool: PgPool,
) -> TestResult {
    use jiff::Timestamp;
    use milestones_core::domains::taskies::{ReferencePush, Rejected};
    use milestones_core::{AppLink, DomainError, Edit, LinkApp, WorkRepository};
    use milestones_database::repositories::PgWorkRepository;
    use serde_json::Value;

    let (owner, other) = owners(&pool).await?;
    let project = record(&pool, owner, "project").await?;
    query("INSERT INTO projects (owner_id, id, title) VALUES ($1, $2, 'Fitness')")
        .bind(owner)
        .bind(project)
        .execute(&pool)
        .await?;
    let leaf = record(&pool, owner, "task").await?;
    let parent = record(&pool, owner, "task").await?;
    let child = record(&pool, owner, "subtask").await?;
    query(
        "INSERT INTO work_items (owner_id, id, project_id, kind, title, title_key)
           VALUES ($1, $2, $3, 'task', 'Cycle', 'cycle'), ($1, $4, $3, 'task', 'Walk', 'walk')",
    )
    .bind(owner)
    .bind(leaf)
    .bind(project)
    .bind(parent)
    .execute(&pool)
    .await?;
    query(
        "INSERT INTO work_items (owner_id, id, project_id, parent_id, kind, title, title_key)
           VALUES ($1, $2, $3, $4, 'subtask', 'Footpaths', 'footpaths')",
    )
    .bind(owner)
    .bind(child)
    .bind(project)
    .bind(parent)
    .execute(&pool)
    .await?;
    query("INSERT INTO work_links (owner_id, project_id, work_id, kind, position, app, server, remote_id)
           VALUES ($1, $2, $3, 'task', 0, 'taskies', 'https://tasks.example.org', 'cycle'),
                  ($1, $2, $4, 'task', 0, 'taskies', 'https://tasks.example.org', 'walk'),
                  ($1, $2, $5, 'subtask', 0, 'taskies', 'https://tasks.example.org', 'footpaths')")
        .bind(owner).bind(project).bind(leaf).bind(parent).bind(child).execute(&pool).await?;
    let repo = PgTaskiesPull::new(pool.clone());
    let reference = |id: &str| {
        AppLink::new(
            LinkApp::Taskies,
            "https://tasks.example.org".into(),
            id.into(),
        )
    };
    let leaf_ref = reference("cycle")?;
    let parent_ref = reference("walk")?;
    let child_ref = reference("footpaths")?;
    let label = record(&pool, owner, "label").await?;
    let assignment = record(&pool, owner, "label_assignment").await?;
    query("INSERT INTO labels (owner_id, id, name, color) VALUES ($1, $2, 'Travel', 1)")
        .bind(owner)
        .bind(label)
        .execute(&pool)
        .await?;
    query(
        "INSERT INTO label_assignments (owner_id, id, project_id, work_id, work_kind, label_id)
           VALUES ($1, $2, $3, $4, 'task', $5)",
    )
    .bind(owner)
    .bind(assignment)
    .bind(project)
    .bind(leaf)
    .bind(label)
    .execute(&pool)
    .await?;
    let source = repo.paired_deletion_state(owner, leaf, &leaf_ref).await?;
    assert!(source.records[0].fields.is_some());
    let base = source.records[0].sequence;
    assert!(
        repo.paired_deletion_state(other, leaf, &leaf_ref)
            .await?
            .records
            .is_empty()
    );
    assert!(
        repo.paired_deletion_state(owner, leaf, &parent_ref)
            .await?
            .records
            .is_empty()
    );
    assert!(
        repo.paired_deletion_state(owner, parent, &parent_ref)
            .await?
            .records
            .is_empty()
    );

    let delete = |id: Uuid, base, reference: AppLink| ReferencePush {
        kind: "tasks".into(),
        id: id.to_string(),
        base: Some(base),
        data: Value::Null,
        completion_for: None,
        notes_for: None,
        title_for: None,
        planning_for: None,
        deletion_for: Some(reference),
    };
    let stale = repo
        .push_references(
            owner,
            0,
            vec![delete(leaf, base - 1, leaf_ref.clone())],
            Some(leaf),
        )
        .await?;
    assert!(matches!(stale.rejected.as_slice(), [Rejected::Conflict(_)]));
    let wrong = repo
        .push_references(
            owner,
            0,
            vec![delete(leaf, base, parent_ref.clone())],
            Some(leaf),
        )
        .await?;
    assert!(matches!(
        wrong.rejected.as_slice(),
        [Rejected::Invalid { .. }]
    ));
    let parent_page = repo.pull_task(owner, 0, parent).await?;
    let parent_base = parent_page.records[0].sequence;
    let refused = repo
        .push_references(
            owner,
            0,
            vec![delete(parent, parent_base, parent_ref.clone())],
            Some(parent),
        )
        .await;
    assert!(
        matches!(refused, Err(DomainError::BusinessRule { rule_code, .. }) if rule_code == "PAIRED_DELETE_UNAVAILABLE")
    );
    assert!(
        repo.pull_task(owner, 0, child).await?.records[0]
            .fields
            .is_some()
    );

    let accepted = repo
        .push_references(
            owner,
            0,
            vec![delete(leaf, base, leaf_ref.clone())],
            Some(leaf),
        )
        .await?;
    let proof = repo.paired_deletion_state(owner, leaf, &leaf_ref).await?;
    assert!(proof.records[0].fields.is_none());
    // The deletion also closes the label assignment, which can move the proof further.
    assert!(proof.records[0].sequence >= accepted.accepted[0].sequence);
    let source: String = sqlx::query_scalar(
        "SELECT source FROM record_activity WHERE owner_id = $1 AND record_id = $2 AND deleted",
    )
    .bind(owner)
    .bind(leaf)
    .fetch_one(&pool)
    .await?;
    assert_eq!(source, "taskies");

    let work = PgWorkRepository::new(pool);
    let (scope, mut task) = work.lookup(owner, parent).await?.expect("parent");
    let edit = Edit {
        owner,
        actor: owner,
        id: parent,
        expected_revision: task.record().revision(),
        at: Timestamp::from_microsecond(Timestamp::now().as_microsecond())?,
    };
    task.delete(edit)?;
    work.save(scope, edit, &task).await?;
    assert!(
        repo.pull_task(owner, 0, child).await?.records[0]
            .fields
            .is_none()
    );
    assert!(
        repo.paired_deletion_state(owner, parent, &parent_ref)
            .await?
            .records
            .is_empty()
    );
    assert!(
        repo.paired_deletion_state(owner, child, &child_ref)
            .await?
            .records
            .is_empty()
    );
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn taskies_time_snapshots_replace_only_the_original_pair_and_preserve_manual_time(
    pool: PgPool,
) -> TestResult {
    use milestones_core::domains::taskies::{ReferencePush, TimeEntry, TimeImport};
    use milestones_core::{AppLink, LinkApp};
    use serde_json::json;

    let (owner, other) = owners(&pool).await?;
    let project = record(&pool, owner, "project").await?;
    query("INSERT INTO projects (owner_id,id,title) VALUES ($1,$2,'Project')")
        .bind(owner)
        .bind(project)
        .execute(&pool)
        .await?;
    let task = record(&pool, owner, "task").await?;
    query("INSERT INTO work_items (owner_id,project_id,id,kind,title,title_key,tracked_minutes,estimate_points)
           VALUES ($1,$2,$3,'task','Exercise','exercise',27,8)")
        .bind(owner).bind(project).bind(task).execute(&pool).await?;
    query(
        "INSERT INTO work_links (owner_id,project_id,work_id,kind,position,app,server,remote_id)
           VALUES ($1,$2,$3,'task',0,'taskies','https://taskies.example.org','walk')",
    )
    .bind(owner)
    .bind(project)
    .bind(task)
    .execute(&pool)
    .await?;
    let linked = AppLink::new(
        LinkApp::Taskies,
        "https://taskies.example.org".into(),
        "walk".into(),
    )?;
    let source = Uuid::now_v7();
    let time = TimeEntry {
        id: "session".into(),
        started_at: 20,
        ended_at: Some(5_020),
        paused_at: None,
        paused_ms: 500,
        note: "Keep this note".into(),
        created_at: 20,
        updated_at: 5_020,
    };
    let repo = PgTaskiesPull::new(pool.clone());
    let base = repo.pull_task(owner, 0, task).await?.records[0].sequence;
    let snapshot = |base, generation, entries| TimeImport {
        task,
        base,
        reference: linked.clone(),
        source_owner: source,
        task_created_at: 1,
        generation,
        entries,
    };
    assert!(
        repo.import_time(other, snapshot(base, 11, vec![time.clone()]))
            .await
            .is_err()
    );
    let first = repo
        .import_time(owner, snapshot(base, 11, vec![time.clone()]))
        .await?;
    assert!(first.sequence > base);
    let unchanged = repo
        .import_time(owner, snapshot(first.sequence, 11, vec![time.clone()]))
        .await?;
    assert_eq!(unchanged.sequence, first.sequence);
    let current = repo.time_entries(owner, task, &linked).await?;
    assert_eq!(current, [time]);
    assert_eq!(current[0].elapsed_ms(), Some(4_500));
    assert!(repo.time_entries(other, task, &linked).await.is_err());
    assert!(
        repo.import_time(owner, snapshot(first.sequence, 11, vec![]))
            .await
            .is_err()
    );
    let unseen = repo
        .import_time(owner, snapshot(first.sequence, 12, current.clone()))
        .await?;
    assert_eq!(unseen.sequence, first.sequence);
    let mut foreign = snapshot(first.sequence, 13, vec![]);
    foreign.source_owner = Uuid::now_v7();
    assert!(repo.import_time(owner, foreign).await.is_err());
    let removed = repo
        .import_time(owner, snapshot(first.sequence, 13, vec![]))
        .await?;
    assert!(removed.sequence > first.sequence);
    assert!(repo.time_entries(owner, task, &linked).await?.is_empty());
    assert!(
        repo.import_time(owner, snapshot(removed.sequence, 12, current))
            .await
            .is_err()
    );

    let saved: (i64, f64) = sqlx::query_as(
        "SELECT tracked_minutes, estimate_points FROM work_items WHERE owner_id = $1 AND id = $2",
    )
    .bind(owner)
    .bind(task)
    .fetch_one(&pool)
    .await?;
    assert_eq!(saved, (27, 8.0));

    let row = repo.pull_task(owner, 0, task).await?;
    let mut unlinked = row.records[0].data().expect("task");
    unlinked["links"] = json!([]);
    let change = ReferencePush {
        kind: "tasks".into(),
        id: task.to_string(),
        base: Some(removed.sequence),
        data: unlinked,
        completion_for: None,
        title_for: None,
        notes_for: None,
        planning_for: None,
        deletion_for: None,
    };
    assert_eq!(
        repo.push_references(owner, 0, vec![change], Some(task))
            .await?
            .accepted
            .len(),
        1
    );
    assert!(repo.time_links(owner, task).await?.is_empty());
    let residue: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM taskies_time WHERE owner_id = $1 AND work_id = $2",
    )
    .bind(owner)
    .bind(task)
    .fetch_one(&pool)
    .await?;
    assert_eq!(residue, 0);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn taskies_label_links_require_the_current_pair_and_the_label_scope(
    pool: PgPool,
) -> TestResult {
    use milestones_core::domains::taskies::PairedLabel;
    use milestones_core::{AppLink, LinkApp};
    use serde_json::json;

    let (owner, other) = owners(&pool).await?;
    let project = record(&pool, owner, "project").await?;
    let outside = record(&pool, owner, "project").await?;
    for id in [project, outside] {
        query("INSERT INTO projects (owner_id,id,title) VALUES ($1,$2,'Project')")
            .bind(owner)
            .bind(id)
            .execute(&pool)
            .await?;
    }
    let task = record(&pool, owner, "task").await?;
    query(
        "INSERT INTO work_items (owner_id,project_id,id,kind,title,title_key)
           VALUES ($1,$2,$3,'task','Exercise','exercise')",
    )
    .bind(owner)
    .bind(project)
    .bind(task)
    .execute(&pool)
    .await?;
    query(
        "INSERT INTO work_links (owner_id,project_id,work_id,kind,position,app,server,remote_id)
           VALUES ($1,$2,$3,'task',0,'taskies','https://taskies.example.org','walk')",
    )
    .bind(owner)
    .bind(project)
    .bind(task)
    .execute(&pool)
    .await?;

    let label = record(&pool, owner, "label").await?;
    let blocked = record(&pool, owner, "label").await?;
    for (id, scope) in [(label, None), (blocked, Some(outside))] {
        query(
            "INSERT INTO labels (owner_id,id,project_id,name,color,description)
               VALUES ($1,$2,$3,'Local label',123,'Keep this description')",
        )
        .bind(owner)
        .bind(id)
        .bind(scope)
        .execute(&pool)
        .await?;
    }
    let repo = PgTaskiesPull::new(pool.clone());
    let eligible = repo.pull_labels(owner, 0, project).await?;
    assert_eq!(
        eligible
            .records
            .iter()
            .map(|record| record.id)
            .collect::<Vec<_>>(),
        [label]
    );
    let before = repo.pull(owner, 0).await?;
    let sequence = |id| {
        before
            .records
            .iter()
            .find(|row| row.id == id)
            .expect("record")
            .sequence
    };
    let reference = |id: &str| {
        AppLink::new(
            LinkApp::Taskies,
            "https://taskies.example.org".into(),
            id.into(),
        )
        .expect("reference")
    };
    let edit = |label, base, linked| PairedLabel {
        label,
        base,
        task,
        task_base: sequence(task),
        task_reference: reference("walk"),
        label_reference: reference("tag"),
        linked,
        assign_project: None,
    };
    assert!(
        repo.pair_label(other, edit(label, sequence(label), true))
            .await
            .is_err()
    );
    assert!(
        repo.pair_label(owner, edit(blocked, sequence(blocked), true))
            .await
            .is_err()
    );
    let mut stale = edit(label, sequence(label), true);
    stale.task_base += 1;
    assert!(repo.pair_label(owner, stale).await.is_err());
    let mut unpaired_assignment = edit(label, sequence(label), true);
    unpaired_assignment.assign_project = Some(project);
    assert!(repo.pair_label(owner, unpaired_assignment).await.is_err());
    let accepted = repo
        .pair_label(owner, edit(label, sequence(label), true))
        .await?;
    assert!(
        repo.pair_label(owner, edit(label, sequence(label), false))
            .await
            .is_err()
    );
    let after = repo.pull(owner, sequence(label)).await?;
    let linked = after
        .records
        .iter()
        .find(|row| row.id == label)
        .expect("label")
        .data()
        .unwrap();
    assert_eq!(linked["projectId"], serde_json::Value::Null);
    assert_eq!(
        linked["links"],
        json!([{"app":"taskies","server":"https://taskies.example.org","id":"tag"}])
    );
    let label_fields: (String, i32, String) =
        sqlx::query_as("SELECT name,color,description FROM labels WHERE owner_id=$1 AND id=$2")
            .bind(owner)
            .bind(label)
            .fetch_one(&pool)
            .await?;
    assert_eq!(
        label_fields,
        ("Local label".into(), 123, "Keep this description".into())
    );
    let unchanged = repo
        .pair_label(owner, edit(label, accepted.sequence, true))
        .await?;
    assert_eq!(unchanged.sequence, accepted.sequence);
    let mut assignment = edit(label, accepted.sequence, true);
    assignment.assign_project = Some(outside);
    assert!(repo.pair_label(owner, assignment).await.is_err());
    let mut assignment = edit(label, accepted.sequence, true);
    assignment.assign_project = Some(project);
    let assigned = repo.pair_label(owner, assignment).await?;
    assert_eq!(assigned.id, task);
    assert!(assigned.sequence > sequence(task));
    let task_data = repo.pull_task(owner, 0, task).await?.records[0]
        .data()
        .unwrap();
    assert_eq!(task_data["labels"], json!([label]));
    let mut replay = edit(label, accepted.sequence, true);
    replay.assign_project = Some(project);
    replay.task_base = assigned.sequence;
    assert_eq!(
        repo.pair_label(owner, replay).await?.sequence,
        assigned.sequence
    );
    let mut removal = edit(label, accepted.sequence, false);
    removal.task_base = assigned.sequence;
    let unlinked = repo.pair_label(owner, removal).await?;
    assert!(unlinked.sequence > accepted.sequence);
    assert_eq!(
        repo.pull_task(owner, 0, task).await?.records[0].sequence,
        assigned.sequence
    );
    Ok(())
}
