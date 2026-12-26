//! SQLx creates a private database for each test using the CI service's DATABASE_URL.
//! Never roll back a schema on the application's configured database.

mod common;

use milestones_database::operations::describe::SCHEMA_TABLES;
use milestones_database::operations::migrate;
use sqlx::PgPool;
use uuid::Uuid;

use crate::common::{TestResult, owners};

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn baseline_is_repeatable_and_reversible(pool: PgPool) -> TestResult {
    let accounts = owners(&pool).await?;
    fixture(&pool, accounts).await?;
    migrate::prepare(&pool, true).await?;
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM sealed_records")
        .fetch_one(&pool)
        .await?;
    assert_eq!(rows, 2);
    for table in SCHEMA_TABLES {
        assert!(exists(&pool, table.name).await?, "missing {}", table.name);
    }
    migrate::MIGRATOR.undo(&pool, 0).await?;
    for table in SCHEMA_TABLES {
        assert!(!exists(&pool, table.name).await?, "left {}", table.name);
    }
    assert!(exists(&pool, "auth.users").await?);
    migrate::prepare(&pool, true).await?;
    assert!(exists(&pool, "sealed_records").await?);
    for name in ["records", "work_items", "search_documents"] {
        assert!(!exists(&pool, name).await?, "readable table {name}");
    }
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
    assert!(exists(&pool, "sealed_records").await?);
    for name in ["records", "work_items", "search_documents"] {
        assert!(!exists(&pool, name).await?, "readable table {name}");
    }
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

/// Seed just the foreign-key graph. The vault service tests exercise the keys and envelopes.
async fn fixture(pool: &PgPool, (owner, other): (Uuid, Uuid)) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO auth.vaults(created_at, updated_at, epoch, user_id, kid, verifier, seal, scheme)
         SELECT now(), now(), 1, id, 'test', 'test', 'test', 'rsauth/v1'
         FROM auth.users WHERE id IN ($1, $2)
         ON CONFLICT DO NOTHING",
    )
    .bind(owner)
    .bind(other)
    .execute(pool)
    .await?;
    sqlx::query(
        "INSERT INTO sealed_accounts(owner_id)
         SELECT user_id FROM auth.vaults WHERE user_id IN ($1,$2)",
    )
    .bind(owner)
    .bind(other)
    .execute(pool)
    .await?;
    sqlx::raw_sql(
        "INSERT INTO sealed_spaces(id, owner_id, kind) SELECT owner_id, owner_id, 'account' FROM sealed_accounts;
         INSERT INTO sealed_records(space_id, id, seq, kind, version, kid, sealed)
         SELECT id, uuidv7(), 1, 'project', 1, repeat('A',22), 'SSQ' FROM sealed_spaces;",
    )
    .execute(pool)
    .await?;
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn ciphertext_requires_valid_metadata_and_existing_owners(pool: PgPool) -> TestResult {
    fixture(&pool, owners(&pool).await?).await?;
    for sql in [
        "UPDATE sealed_records SET version=0",
        "UPDATE sealed_records SET seq=0",
        "UPDATE sealed_records SET kind='unknown'",
        "UPDATE sealed_records SET kid='short'",
        "UPDATE sealed_records SET sealed='readable text'",
        "UPDATE sealed_spaces SET kind='goal' WHERE id=owner_id",
    ] {
        rejects(&pool, sql, "23514").await;
    }
    for sql in [
        "UPDATE sealed_records SET space_id=uuidv7()",
        "INSERT INTO sealed_accounts(owner_id) VALUES (uuidv7())",
        "INSERT INTO sealed_files(id,owner_id,byte_size) VALUES (uuidv7(),uuidv7(),64)",
        "INSERT INTO attachment_uploads(file_id,owner_id,byte_size) VALUES (uuidv7(),uuidv7(),64)",
    ] {
        rejects(&pool, sql, "23503").await;
    }
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn tombstones_keep_ids_and_cannot_be_revived_by_a_different_owner(
    pool: PgPool,
) -> TestResult {
    fixture(&pool, owners(&pool).await?).await?;
    sqlx::raw_sql(
        "UPDATE sealed_records SET removed=true;
         INSERT INTO sealed_records(space_id,id,seq,kind,version,kid,sealed,removed)
         SELECT a.space_id,b.id,2,b.kind,1,b.kid,b.sealed,true
         FROM sealed_records a JOIN sealed_records b ON a.space_id<>b.space_id;",
    )
    .execute(&pool)
    .await?;
    rejects(
        &pool,
        "UPDATE sealed_records SET removed=false WHERE seq=2",
        "23505",
    )
    .await;
    sqlx::query("UPDATE sealed_records SET removed=false WHERE seq=1")
        .execute(&pool)
        .await?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM record_reservations")
        .fetch_one(&pool)
        .await?;
    assert_eq!(count, 2);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn starting_over_cascades_through_records_memberships_quotas_and_mcp(
    pool: PgPool,
) -> TestResult {
    let (owner, other) = owners(&pool).await?;
    fixture(&pool, (owner, other)).await?;
    let groups: Vec<Uuid> = sqlx::query_scalar(
        "INSERT INTO sealed_spaces(id,owner_id,kind,record_id)
         SELECT uuidv7(),owner_id,'goal',uuidv7() FROM sealed_accounts ORDER BY owner_id
         RETURNING id",
    )
    .fetch_all(&pool)
    .await?;
    for (account, partner) in [(owner, other), (other, owner)] {
        sqlx::query(
            "INSERT INTO sealed_members(space_id,account_id,role,invited_as,accepted_at)
             SELECT id,$2,'editor','fixture',now() FROM sealed_spaces WHERE owner_id=$1 AND kind='goal'",
        )
        .bind(account)
        .bind(partner)
        .execute(&pool)
        .await?;
    }
    sqlx::raw_sql(
        "INSERT INTO mcp_settings (owner_id, enabled, allow_destructive) SELECT owner_id, true, true FROM sealed_accounts;
         INSERT INTO owner_changes(owner_id,revision) SELECT owner_id, 1 FROM sealed_accounts;
         INSERT INTO attachment_uploads(file_id,owner_id,byte_size) SELECT uuidv7(), owner_id, 64 FROM sealed_accounts;
         INSERT INTO sealed_files(id,owner_id,byte_size) SELECT uuidv7(), owner_id, 64 FROM sealed_accounts;",
    )
    .execute(&pool)
    .await?;
    sqlx::query("DELETE FROM auth.vaults WHERE user_id=$1")
        .bind(owner)
        .execute(&pool)
        .await?;
    let counts: (i64, i64, i64, i64, i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM sealed_records),
                (SELECT count(*) FROM sealed_members),
                (SELECT count(*) FROM sealed_spaces WHERE id=ANY($1)),
                (SELECT count(*) FROM retired_groups WHERE id=ANY($1)),
                (SELECT count(*) FROM retired_attachments WHERE owner_id=$2),
                (SELECT count(*) FROM mcp_settings WHERE owner_id=$2),
                (SELECT count(*) FROM owner_changes WHERE owner_id=$2) +
                (SELECT count(*) FROM attachment_uploads WHERE owner_id=$2)",
    )
    .bind(groups)
    .bind(owner)
    .fetch_one(&pool)
    .await?;
    assert_eq!(counts, (1, 0, 1, 1, 1, 0, 0));
    Ok(())
}
