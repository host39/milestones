//! SQLx creates a private database for each test using the CI service's DATABASE_URL.
//! Never roll back a schema on the application's configured database.

use milestones_core::BoxError;
use milestones_database::operations::describe::SCHEMA_TABLES;
use milestones_database::operations::migrate;
use sqlx::PgPool;

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn baseline_is_repeatable_and_reversible(pool: PgPool) -> Result<(), BoxError> {
    migrate::run(&pool).await?;
    fixture(&pool).await?;
    migrate::run(&pool).await?;
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM records")
        .fetch_one(&pool)
        .await?;
    assert_eq!(rows, 9);
    for table in SCHEMA_TABLES {
        assert!(exists(&pool, table.name).await?, "missing {}", table.name);
    }
    migrate::MIGRATOR.undo(&pool, 0).await?;
    for table in SCHEMA_TABLES {
        assert!(!exists(&pool, table.name).await?, "left {}", table.name);
    }
    migrate::run(&pool).await?;
    assert!(exists(&pool, "work_items").await?);
    fixture(&pool).await?;
    Ok(())
}

async fn exists(pool: &PgPool, table: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL")
        .bind(table)
        .fetch_one(pool)
        .await
}

async fn rejects(pool: &PgPool, sql: &'static str, state: &str) {
    let error = sqlx::raw_sql(sql).execute(pool).await.expect_err(sql);
    let database = error.as_database_error().expect("database constraint");
    assert_eq!(database.code().as_deref(), Some(state), "{sql}: {error}");
}

// Each account has the same hierarchy, with distinct entity IDs. A second unassigned
// project in the first account lets us test parent scope within that account.
async fn fixture(pool: &PgPool) -> sqlx::Result<()> {
    sqlx::raw_sql(
        "INSERT INTO records (id, owner_id, kind, created_at, updated_at)
         SELECT uuidv7(), owner_id, kind, -1, 0
         FROM (VALUES (gen_random_uuid()), (gen_random_uuid())) AS accounts(owner_id)
         CROSS JOIN (VALUES ('goal'), ('project'), ('task'), ('subtask')) AS types(kind);

         INSERT INTO goals (id, owner_id, title, color)
         SELECT id, owner_id, 'Health', 16777215 FROM records WHERE kind = 'goal';

         INSERT INTO projects (id, owner_id, goal_id, title, start_date, end_date)
         SELECT r.id, r.owner_id, g.id, 'Race', '0001-01-01', '9999-12-31'
         FROM records r JOIN goals g USING (owner_id) WHERE r.kind = 'project';

         INSERT INTO work_items (id, owner_id, kind, project_id, title, start_date, due_date)
         SELECT r.id, r.owner_id, r.kind, p.id, 'Exercise', '2028-02-29', '2028-02-29'
         FROM records r JOIN projects p USING (owner_id) WHERE r.kind = 'task';

         INSERT INTO work_items (id, owner_id, kind, project_id, parent_id, title, estimate_points, tracked_minutes)
         SELECT r.id, r.owner_id, r.kind, t.project_id, t.id, 'Warm up', 0.5, 4294967295
         FROM records r JOIN work_items t USING (owner_id) WHERE r.kind = 'subtask';

         WITH extra AS (
           INSERT INTO records (id, owner_id, kind, created_at, updated_at)
           SELECT uuidv7(), owner_id, 'project', 0, 0 FROM goals LIMIT 1 RETURNING id, owner_id
         )
         INSERT INTO projects (id, owner_id, title, start_date)
         SELECT id, owner_id, 'Inbox', '2026-12-19' FROM extra;",
    ).execute(pool).await?;
    Ok(())
}

#[sqlx::test(migrator = "milestones_database::operations::migrate::MIGRATOR")]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn hierarchy_enforces_owner_kind_and_depth(pool: PgPool) -> sqlx::Result<()> {
    fixture(&pool).await?;
    let leaves: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM work_items WHERE kind = 'subtask' AND estimate_points = 0.5 AND tracked_minutes = 4294967295",
    ).fetch_one(&pool).await?;
    assert_eq!(leaves, 2);
    for sql in [
        "UPDATE projects p SET goal_id = g.id FROM goals g WHERE p.owner_id <> g.owner_id",
        "UPDATE work_items w SET project_id = p.id FROM projects p WHERE w.owner_id <> p.owner_id",
        "UPDATE work_items w SET project_id = p.id FROM projects p WHERE p.title = 'Inbox' AND w.kind = 'subtask' AND p.owner_id = w.owner_id",
        "UPDATE work_items SET parent_id = id WHERE kind = 'subtask'",
        "INSERT INTO projects (id, owner_id, title) SELECT id, owner_id, title FROM goals",
        "UPDATE goals g SET owner_id = other.owner_id FROM goals other WHERE g.id <> other.id",
    ] {
        rejects(&pool, sql, "23503").await;
    }
    for sql in [
        "UPDATE work_items SET parent_id = NULL WHERE kind = 'subtask'",
        "UPDATE work_items SET parent_id = id WHERE kind = 'task'",
        "UPDATE work_items SET parent_kind = 'subtask' WHERE kind = 'subtask'",
    ] {
        rejects(&pool, sql, "23514").await;
    }
    Ok(())
}

#[sqlx::test(migrator = "milestones_database::operations::migrate::MIGRATOR")]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn records_reserve_ids_and_validate_lifecycle(pool: PgPool) -> sqlx::Result<()> {
    fixture(&pool).await?;
    for sql in [
        "UPDATE records SET created_at = 1",
        "UPDATE records SET revision = 0",
        "UPDATE records SET deleted_at = -1",
        "INSERT INTO records (id, owner_id, kind, created_at, updated_at) VALUES (gen_random_uuid(), gen_random_uuid(), 'goal', 0, 0)",
        "INSERT INTO records (id, owner_id, kind, created_at, updated_at) VALUES ('00000000-0000-7000-0000-000000000000', gen_random_uuid(), 'goal', 0, 0)",
        "INSERT INTO records (id, owner_id, kind, created_at, updated_at) VALUES (uuidv7(), '00000000-0000-0000-0000-000000000000', 'goal', 0, 0)",
        "INSERT INTO records (id, owner_id, kind, created_at, updated_at) VALUES (uuidv7(), gen_random_uuid(), 'unknown', 0, 0)",
    ] {
        rejects(&pool, sql, "23514").await;
    }
    sqlx::query(
        "UPDATE records SET revision = 2, updated_at = 1, deleted_at = 1 WHERE kind = 'subtask'",
    )
    .execute(&pool)
    .await?;
    rejects(
        &pool,
        "INSERT INTO records (id, owner_id, kind, created_at, updated_at)
         SELECT id, gen_random_uuid(), 'goal', 0, 0 FROM records WHERE deleted_at IS NOT NULL",
        "23505",
    )
    .await;
    Ok(())
}

#[sqlx::test(migrator = "milestones_database::operations::migrate::MIGRATOR")]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn planning_fields_match_domain_bounds(pool: PgPool) -> sqlx::Result<()> {
    fixture(&pool).await?;
    for sql in [
        "UPDATE goals SET title = '  '",
        "UPDATE goals SET sort_order = 4294967296",
        "UPDATE projects SET title = repeat('x', 161)",
        "UPDATE projects SET color = 16777216",
        "UPDATE projects SET start_date = '0001-01-01 BC'",
        "UPDATE projects SET end_date = '10000-01-01'",
        "UPDATE projects SET start_date = '2027-01-01', end_date = '2026-12-31'",
        "UPDATE projects SET status = 'done'",
        "UPDATE work_items SET due_date = '2028-02-28'",
        "UPDATE work_items SET status = 'completed'",
        "UPDATE work_items SET priority = 'invalid'",
        "UPDATE work_items SET tracked_minutes = -1",
        "UPDATE work_items SET estimate_points = 'NaN'",
        "UPDATE work_items SET estimate_points = 100000.5",
    ] {
        rejects(&pool, sql, "23514").await;
    }
    sqlx::query("UPDATE projects SET archived = true WHERE goal_id IS NULL")
        .execute(&pool)
        .await?;
    let detached: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM projects p JOIN records r USING (id)
         WHERE p.archived AND p.goal_id IS NULL AND r.deleted_at IS NULL",
    )
    .fetch_one(&pool)
    .await?;
    assert_eq!(detached, 1);
    Ok(())
}
