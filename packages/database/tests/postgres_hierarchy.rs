//! SQLx creates a private database for each test using the CI service's DATABASE_URL.
//! Never roll back a schema on the application's configured database.

mod common;

use milestones_database::operations::describe::SCHEMA_TABLES;
use milestones_database::operations::migrate;
use rsauth::AuthError;
use sqlx::PgPool;
use uuid::Uuid;

use crate::common::{TestResult, administrator, invite, owners};

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn baseline_is_repeatable_and_reversible(pool: PgPool) -> TestResult {
    let accounts = owners(&pool).await?;
    fixture(&pool, accounts).await?;
    migrate::prepare(&pool, true).await?;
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
    assert!(exists(&pool, "auth.users").await?);
    migrate::prepare(&pool, true).await?;
    assert!(exists(&pool, "work_items").await?);
    fixture(&pool, accounts).await?;
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn startup_respects_manual_mode_and_rejects_changed_history(pool: PgPool) -> TestResult {
    assert!(migrate::prepare(&pool, false).await.is_err());
    assert!(!exists(&pool, "_sqlx_migrations").await?);
    assert!(!exists(&pool, "auth.users").await?);
    migrate::prepare(&pool, true).await?;
    assert!(exists(&pool, "auth.users").await?);
    assert!(exists(&pool, "work_items").await?);
    migrate::prepare(&pool, false).await?;
    migrate::prepare(&pool, true).await?;
    sqlx::query("UPDATE _sqlx_migrations SET checksum = 'changed'::bytea")
        .execute(&pool)
        .await?;
    assert!(migrate::prepare(&pool, false).await.is_err());
    assert!(migrate::prepare(&pool, true).await.is_err());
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

// A second unassigned project in one account tests parent scope within that account.
async fn fixture(pool: &PgPool, (owner, other): (Uuid, Uuid)) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO records (id, owner_id, kind, created_at, updated_at)
         SELECT uuidv7(), owner_id, kind, -1, 0
         FROM (VALUES ($1::uuid), ($2::uuid)) AS accounts(owner_id)
         CROSS JOIN (VALUES ('goal'), ('project'), ('task'), ('subtask')) AS types(kind)",
    )
    .bind(owner)
    .bind(other)
    .execute(pool)
    .await?;
    sqlx::raw_sql(
        "INSERT INTO goals (id, owner_id, title, color)
         SELECT id, owner_id, 'Health', 16777215 FROM records WHERE kind = 'goal';

         INSERT INTO projects (id, owner_id, goal_id, title, start_date, end_date)
         SELECT r.id, r.owner_id, g.id, 'Race', '0001-01-01', '9999-12-31'
         FROM records r JOIN goals g USING (owner_id) WHERE r.kind = 'project';

         INSERT INTO work_items (id, owner_id, kind, project_id, title, title_key, start_date, due_date)
         SELECT r.id, r.owner_id, r.kind, p.id, 'Exercise', 'exercise', '2028-02-29', '2028-02-29'
         FROM records r JOIN projects p USING (owner_id) WHERE r.kind = 'task';

         INSERT INTO work_items (id, owner_id, kind, project_id, parent_id, title, title_key, estimate_points, tracked_minutes)
         SELECT r.id, r.owner_id, r.kind, t.project_id, t.id, 'Warm up', 'warm up', 0.5, 4294967295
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

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn hierarchy_enforces_owner_kind_and_depth(pool: PgPool) -> TestResult {
    fixture(&pool, owners(&pool).await?).await?;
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

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn records_reserve_ids_and_validate_lifecycle(pool: PgPool) -> TestResult {
    fixture(&pool, owners(&pool).await?).await?;
    for sql in [
        "UPDATE records SET created_at = 1",
        "UPDATE records SET revision = 0",
        "UPDATE records SET deleted_at = -1",
        "INSERT INTO records (id, owner_id, kind, created_at, updated_at) SELECT gen_random_uuid(), owner_id, 'goal', 0, 0 FROM goals",
        "INSERT INTO records (id, owner_id, kind, created_at, updated_at) SELECT '00000000-0000-7000-0000-000000000000', owner_id, 'goal', 0, 0 FROM goals",
        "INSERT INTO records (id, owner_id, kind, created_at, updated_at) VALUES (uuidv7(), '00000000-0000-0000-0000-000000000000', 'goal', 0, 0)",
        "INSERT INTO records (id, owner_id, kind, created_at, updated_at) SELECT uuidv7(), owner_id, 'unknown', 0, 0 FROM goals",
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
         SELECT r.id, g.owner_id, 'goal', 0, 0 FROM records r
         JOIN goals g ON g.owner_id <> r.owner_id WHERE r.deleted_at IS NOT NULL",
        "23505",
    )
    .await;
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn planning_fields_match_domain_bounds(pool: PgPool) -> TestResult {
    fixture(&pool, owners(&pool).await?).await?;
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

async fn insert_record(pool: &PgPool, owner: Uuid) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO records (id, owner_id, kind, created_at, updated_at)
         VALUES (uuidv7(), $1, 'goal', 0, 0)",
    )
    .bind(owner)
    .execute(pool)
    .await?;
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn records_require_existing_owners(pool: PgPool) -> TestResult {
    let (auth, actor) = administrator(&pool).await?;
    let unused = invite(&auth, &actor, "unused").await?;
    auth.admin().delete(&actor, unused).await?;

    let error = insert_record(&pool, unused.as_uuid())
        .await
        .expect_err("deleted owner");
    let database = error.as_database_error().expect("foreign key violation");
    assert_eq!(database.code().as_deref(), Some("23503"));

    let checks_immediately: bool = sqlx::query_scalar(
        "SELECT confdeltype = 'a' AND NOT condeferrable FROM pg_constraint
         WHERE conrelid = 'records'::regclass AND confrelid = 'auth.users'::regclass
           AND conname = $1 AND contype = 'f'",
    )
    .bind(database.constraint().expect("owner constraint"))
    .fetch_one(&pool)
    .await?;
    assert!(
        checks_immediately,
        "the owner foreign key must check ownership at the end of the statement"
    );
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn tombstones_retain_owners(pool: PgPool) -> TestResult {
    let (auth, actor) = administrator(&pool).await?;
    let owner = invite(&auth, &actor, "owner").await?;
    insert_record(&pool, owner.as_uuid()).await?;
    let live = auth.admin().delete(&actor, owner).await;
    assert!(matches!(live, Err(AuthError::UserInUse)), "{live:?}");

    let deleted = sqlx::query(
        "UPDATE records SET revision = 2, updated_at = 1, deleted_at = 1 WHERE owner_id = $1",
    )
    .bind(owner.as_uuid())
    .execute(&pool)
    .await?;
    assert_eq!(deleted.rows_affected(), 1);
    let tombstoned = auth.admin().delete(&actor, owner).await;
    assert!(
        matches!(tombstoned, Err(AuthError::UserInUse)),
        "{tombstoned:?}"
    );
    Ok(())
}
