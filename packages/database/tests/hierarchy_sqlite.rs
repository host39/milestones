use milestones_database::operations::migrate::SQLITE_MIGRATOR;
use sqlx::error::ErrorKind;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions, SqliteQueryResult};
use sqlx::types::Uuid;
use sqlx::{SqlitePool, query, query_as, query_scalar};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const CHECK: ErrorKind = ErrorKind::CheckViolation;
const FOREIGN_KEY: ErrorKind = ErrorKind::ForeignKeyViolation;

const INSERT_RECORD: &str =
    "INSERT INTO records (id, owner_id, kind, created_at, updated_at) VALUES (?, ?, ?, -1, 0)";

#[derive(Clone, Copy)]
struct Hierarchy {
    goal: Uuid,
    project: Uuid,
    task: Uuid,
    subtask: Uuid,
}

async fn memory_pool() -> Result<SqlitePool, sqlx::Error> {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .in_memory(true)
                .foreign_keys(true),
        )
        .await?;
    assert_eq!(
        query_scalar::<_, i64>("PRAGMA foreign_keys")
            .fetch_one(&pool)
            .await?,
        1
    );
    Ok(pool)
}

async fn fixture(pool: &SqlitePool, owner: Uuid) -> Result<Hierarchy, sqlx::Error> {
    let [goal, project, task, subtask] = std::array::from_fn(|_| Uuid::now_v7());
    for (id, kind) in [
        (goal, "goal"),
        (project, "project"),
        (task, "task"),
        (subtask, "subtask"),
    ] {
        query(INSERT_RECORD)
            .bind(id)
            .bind(owner)
            .bind(kind)
            .execute(pool)
            .await?;
    }
    query("INSERT INTO goals (id, owner_id, title, color) VALUES (?, ?, 'Health', 16777215)")
        .bind(goal)
        .bind(owner)
        .execute(pool)
        .await?;
    query(
        "INSERT INTO projects (id, owner_id, goal_id, title, end_date)
         VALUES (?, ?, ?, 'Physical Health', '9999-12-31')",
    )
    .bind(project)
    .bind(owner)
    .bind(goal)
    .execute(pool)
    .await?;
    query(
        "INSERT INTO work_items (id, owner_id, kind, project_id, title, title_key)
         VALUES (?, ?, 'task', ?, 'Exercise', 'exercise')",
    )
    .bind(task)
    .bind(owner)
    .bind(project)
    .execute(pool)
    .await?;
    query(
        "INSERT INTO work_items (id, owner_id, kind, project_id, parent_id, title, title_key, priority,
                                 start_date, due_date, estimate_points, tracked_minutes, sort_order)
         VALUES (?, ?, 'subtask', ?, ?, 'Warm Up', 'warm up', 'urgent', '2024-02-29', '2024-02-29',
                 0.5, 0, 4294967295)",
    )
    .bind(subtask)
    .bind(owner)
    .bind(project)
    .bind(task)
    .execute(pool)
    .await?;
    Ok(Hierarchy {
        goal,
        project,
        task,
        subtask,
    })
}

fn rejects(result: Result<SqliteQueryResult, sqlx::Error>, kind: ErrorKind) {
    let error = result.expect_err("schema rejects invalid hierarchy data");
    assert_eq!(
        error.as_database_error().map(|error| error.kind()),
        Some(kind),
        "{error}"
    );
}

#[tokio::test]
async fn sqlite_baseline_can_migrate_and_revert_a_populated_hierarchy_twice() -> TestResult {
    let pool = memory_pool().await?;
    let owner = Uuid::from_u128(1);
    for _ in 0..2 {
        SQLITE_MIGRATOR.run(&pool).await?;
        SQLITE_MIGRATOR.run(&pool).await?;
        let row = fixture(&pool, owner).await?;
        let attachment = Uuid::now_v7();
        query(INSERT_RECORD)
            .bind(attachment)
            .bind(owner)
            .bind("attachment")
            .execute(&pool)
            .await?;
        query(
            "INSERT INTO attachments
             (id, file_id, owner_id, project_id, work_id, work_kind, file_name, media_type, byte_size)
             VALUES (?, ?, ?, ?, ?, 'subtask', 'Steps.txt', 'text/plain', 0)",
        )
        .bind(attachment)
        .bind(attachment)
        .bind(owner)
        .bind(row.project)
        .bind(row.subtask)
        .execute(&pool)
        .await?;

        let dates = query_as::<_, (Option<String>, Option<String>)>(
            "SELECT start_date, due_date FROM work_items WHERE id = ?",
        )
        .bind(row.task)
        .fetch_one(&pool)
        .await?;
        assert_eq!(dates, (None, None));
        let task = query_as::<_, (Uuid, String, f64, i64, i64)>(
            "SELECT parent_id, status, estimate_points, tracked_minutes, sort_order FROM work_items WHERE id = ?",
        )
        .bind(row.subtask).fetch_one(&pool).await?;
        assert_eq!(task, (row.task, "todo".into(), 0.5, 0, i64::from(u32::MAX)));
        let project = query_as::<_, (Option<Uuid>, bool, String)>(
            "SELECT goal_id, archived, status FROM projects WHERE id = ?",
        )
        .bind(row.project)
        .fetch_one(&pool)
        .await?;
        assert_eq!(project, (Some(row.goal), false, "open".into()));

        query("UPDATE projects SET goal_id = NULL, start_date = '0001-01-01' WHERE id = ?")
            .bind(row.project)
            .execute(&pool)
            .await?;
        query("UPDATE records SET updated_at = -1, deleted_at = -1, revision = 2 WHERE id = ?")
            .bind(row.subtask)
            .execute(&pool)
            .await?;
        assert_eq!(
            query_scalar::<_, i64>("SELECT deleted_at FROM records WHERE id = ?")
                .bind(row.subtask)
                .fetch_one(&pool)
                .await?,
            -1
        );

        SQLITE_MIGRATOR.undo(&pool, 0).await?;
        SQLITE_MIGRATOR.undo(&pool, 0).await?;
        let count: i64 = query_scalar(
            "SELECT count(*) FROM sqlite_schema
             WHERE name IN ('records', 'goals', 'projects', 'work_items', 'attachments',
                            'record_activity', 'immutable_activity_update', 'immutable_activity_delete',
                            'immutable_activity_replace', 'owner_changes', 'record_changes', 'owner_record_inserted', 'owner_record_changed',
                            'search_documents', 'search_index', 'forget_document',
                            'index_document', 'unindex_document', 'reindex_document',
                            'project_fields', 'project_fields_order_idx', 'project_field_options', 'project_field_iterations',
                            'project_views', 'project_views_order_idx',
                            'task_field_values', 'task_field_values_field_idx',
                            'view_task_order', 'view_task_order_task_idx',
                            'projects_goal_idx', 'work_items_parent_idx', 'attachments_work_idx',
                            'labels', 'label_assignments', 'labels_project_idx',
                            'label_assignments_live_idx', 'label_assignments_work_idx',
                            'label_assignments_label_idx', 'deactivate_label_assignment')",
        )
        .fetch_one(&pool)
        .await?;
        assert_eq!(count, 0);
    }
    Ok(())
}

#[tokio::test]
async fn sqlite_baseline_enforces_owner_kind_project_and_parent_references() -> TestResult {
    let pool = memory_pool().await?;
    SQLITE_MIGRATOR.run(&pool).await?;
    let owner = Uuid::from_u128(1);
    let other_owner = Uuid::from_u128(2);
    let row = fixture(&pool, owner).await?;
    let same_owner = fixture(&pool, owner).await?;
    let foreign_owner = fixture(&pool, other_owner).await?;

    rejects(
        query(INSERT_RECORD)
            .bind(row.goal)
            .bind(other_owner)
            .bind("task")
            .execute(&pool)
            .await,
        ErrorKind::UniqueViolation,
    );
    rejects(
        query("INSERT INTO goals (id, owner_id, title) VALUES (?, ?, 'Wrong kind')")
            .bind(row.task)
            .bind(owner)
            .execute(&pool)
            .await,
        FOREIGN_KEY,
    );
    rejects(
        query("UPDATE goals SET owner_id = ? WHERE id = ?")
            .bind(other_owner)
            .bind(row.goal)
            .execute(&pool)
            .await,
        FOREIGN_KEY,
    );
    rejects(
        query("UPDATE projects SET goal_id = ? WHERE id = ?")
            .bind(foreign_owner.goal)
            .bind(row.project)
            .execute(&pool)
            .await,
        FOREIGN_KEY,
    );
    rejects(
        query("UPDATE work_items SET project_id = ? WHERE id = ?")
            .bind(foreign_owner.project)
            .bind(row.task)
            .execute(&pool)
            .await,
        FOREIGN_KEY,
    );
    for parent in [
        row.subtask,
        same_owner.task,
        foreign_owner.task,
        Uuid::now_v7(),
    ] {
        rejects(
            query("UPDATE work_items SET parent_id = ? WHERE id = ?")
                .bind(parent)
                .bind(row.subtask)
                .execute(&pool)
                .await,
            FOREIGN_KEY,
        );
    }
    rejects(
        query("UPDATE work_items SET parent_id = NULL WHERE id = ?")
            .bind(row.subtask)
            .execute(&pool)
            .await,
        ErrorKind::CheckViolation,
    );
    rejects(
        query("UPDATE work_items SET parent_id = ? WHERE id = ?")
            .bind(row.task)
            .bind(row.task)
            .execute(&pool)
            .await,
        ErrorKind::CheckViolation,
    );
    Ok(())
}

#[tokio::test]
async fn sqlite_baseline_enforces_record_times_and_planning_bounds() -> TestResult {
    let pool = memory_pool().await?;
    SQLITE_MIGRATOR.run(&pool).await?;
    let owner = Uuid::from_u128(1);
    let row = fixture(&pool, owner).await?;
    for id in [
        Uuid::nil(),
        Uuid::from_u128(0x00000000000070000000000000000001),
    ] {
        rejects(
            query(INSERT_RECORD)
                .bind(id)
                .bind(owner)
                .bind("goal")
                .execute(&pool)
                .await,
            CHECK,
        );
    }
    rejects(
        query(INSERT_RECORD)
            .bind([1_u8; 15].as_slice())
            .bind(owner)
            .bind("goal")
            .execute(&pool)
            .await,
        CHECK,
    );
    rejects(
        query(INSERT_RECORD)
            .bind(Uuid::now_v7())
            .bind(Uuid::nil())
            .bind("goal")
            .execute(&pool)
            .await,
        CHECK,
    );

    for statement in [
        "UPDATE records SET updated_at = -2 WHERE id = ?",
        "UPDATE records SET deleted_at = 1 WHERE id = ?",
        "UPDATE records SET revision = 0 WHERE id = ?",
    ] {
        rejects(query(statement).bind(row.goal).execute(&pool).await, CHECK);
    }
    rejects(
        query(
            "UPDATE projects SET start_date = '2024-03-01', end_date = '2024-02-29' WHERE id = ?",
        )
        .bind(row.project)
        .execute(&pool)
        .await,
        CHECK,
    );
    for date in [
        "0000-01-01",
        "1900-02-29",
        "2024-02-30",
        "2024-2-09",
        "2024-02-09 00:00:00",
    ] {
        rejects(
            query("UPDATE projects SET end_date = ? WHERE id = ?")
                .bind(date)
                .bind(row.project)
                .execute(&pool)
                .await,
            CHECK,
        );
        rejects(
            query("UPDATE work_items SET due_date = ? WHERE id = ?")
                .bind(date)
                .bind(row.task)
                .execute(&pool)
                .await,
            CHECK,
        );
    }
    for statement in [
        "UPDATE work_items SET start_date = '2024-03-01' WHERE id = ?",
        "UPDATE work_items SET estimate_points = 100000.5 WHERE id = ?",
        "UPDATE work_items SET tracked_minutes = -1 WHERE id = ?",
        "UPDATE work_items SET sort_order = 4294967296 WHERE id = ?",
        "UPDATE work_items SET priority = 'unspecified' WHERE id = ?",
    ] {
        rejects(
            query(statement).bind(row.subtask).execute(&pool).await,
            CHECK,
        );
    }
    rejects(
        query("UPDATE goals SET color = 16777216 WHERE id = ?")
            .bind(row.goal)
            .execute(&pool)
            .await,
        CHECK,
    );
    Ok(())
}
