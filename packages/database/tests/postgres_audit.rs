mod common;

use crate::common::{TestResult, owners};
use milestones_core::PaginationOptions;
use milestones_database::repositories::{PgAuditRepository, PgBackupRepository};
use sqlx::PgPool;
use uuid::Uuid;

const UNBLOCK: &str = "ALTER TABLE security_audit DROP CONSTRAINT reject_event";
const REJECT: &str =
    "ALTER TABLE security_audit ADD CONSTRAINT reject_event CHECK (false) NOT VALID";

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn events_commit_exactly_with_export_transitions(pool: PgPool) -> TestResult {
    let (owner, _) = owners(&pool).await?;
    let exports = PgBackupRepository::new(pool.clone());
    let audit = PgAuditRepository::new(pool.clone());
    let page = PaginationOptions::default();
    sqlx::query(REJECT).execute(&pool).await?;
    assert!(exports.enqueue(owner, None, None, true).await.is_err());
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM backup_exports")
            .fetch_one(&pool)
            .await?,
        0
    );
    sqlx::query(UNBLOCK).execute(&pool).await?;
    let peer = "2001:db8::42";
    let queued = exports
        .enqueue(owner, Some(peer.parse()?), None, true)
        .await?
        .expect("matching options");
    assert_eq!(
        exports
            .enqueue(owner, None, None, true)
            .await?
            .expect("matching options")
            .id,
        queued.id
    );
    let first = exports.claim(Uuid::now_v7()).await?.expect("queued");
    let current = exports.claim(Uuid::now_v7()).await?.expect("interrupted");
    assert!(!exports.publish(&first, 100).await?);
    exports.fail(&first, None).await?;
    assert_eq!(audit.list(None, page).await?.total, 1);
    sqlx::query(REJECT).execute(&pool).await?;
    assert!(exports.publish(&current, 100).await.is_err());
    assert_eq!(exports.get(owner, queued.id).await?.state, "running");
    sqlx::query(UNBLOCK).execute(&pool).await?;
    assert!(exports.publish(&current, 100).await?);
    assert!(!exports.publish(&current, 100).await?);
    assert_eq!(exports.get(owner, queued.id).await?.state, "ready");
    let events = audit.list(None, page).await?;
    assert_eq!(events.total, 2);
    for event in &events.items {
        assert_eq!(event.actor_id, owner);
        assert_eq!(event.peer_address.as_deref(), Some(peer));
    }
    assert_eq!(events.items[0].outcome, "succeeded");
    assert_eq!(events.items[1].outcome, "accepted");
    assert_retries(&pool, &exports, &audit, owner).await
}

async fn assert_retries(
    pool: &PgPool,
    exports: &PgBackupRepository,
    audit: &PgAuditRepository,
    owner: Uuid,
) -> TestResult {
    let page = PaginationOptions::default();
    let next = exports
        .enqueue(owner, None, None, true)
        .await?
        .expect("matching options");
    for _ in 0..2 {
        let retry = exports.claim(Uuid::now_v7()).await?.expect("attempt");
        exports.fail(&retry, None).await?;
        assert_eq!(exports.get(owner, next.id).await?.state, "queued");
        assert_eq!(audit.list(None, page).await?.total, 3);
        sqlx::query("UPDATE backup_exports SET next_attempt=now() WHERE id=$1")
            .bind(next.id)
            .execute(pool)
            .await?;
    }
    assert_terminal_failure(pool, exports, audit, owner, next.id).await?;
    assert_replacement(exports, audit, owner, next.id).await
}

async fn assert_terminal_failure(
    pool: &PgPool,
    exports: &PgBackupRepository,
    audit: &PgAuditRepository,
    owner: Uuid,
    id: Uuid,
) -> TestResult {
    let last = exports.claim(Uuid::now_v7()).await?.expect("final attempt");
    sqlx::query(REJECT).execute(pool).await?;
    assert!(exports.fail(&last, None).await.is_err());
    assert_eq!(exports.get(owner, id).await?.state, "running");
    sqlx::query(UNBLOCK).execute(pool).await?;
    exports.fail(&last, None).await?;
    exports.fail(&last, None).await?;
    assert_eq!(exports.get(owner, id).await?.state, "failed");
    let outcomes = audit
        .list(Some("backup.export"), PaginationOptions::default())
        .await?;
    assert_eq!(outcomes.total, 2);
    assert_eq!(outcomes.items[0].outcome, "failed");
    assert_eq!(outcomes.items[0].peer_address, None);
    assert_eq!(outcomes.items[1].outcome, "succeeded");
    Ok(())
}

async fn assert_replacement(
    exports: &PgBackupRepository,
    audit: &PgAuditRepository,
    owner: Uuid,
    failed_id: Uuid,
) -> TestResult {
    let page = PaginationOptions::default();
    let replacement = exports
        .enqueue(owner, Some("192.0.2.4".parse()?), None, true)
        .await?
        .expect("matching options");
    assert_ne!(replacement.id, failed_id);
    assert_eq!(audit.list(None, page).await?.total, 5);
    let fresh = exports.claim(Uuid::now_v7()).await?.expect("replacement");
    assert!(exports.publish(&fresh, 50).await?);
    let log = audit.list(None, page).await?;
    assert_eq!(log.items[0].peer_address.as_deref(), Some("192.0.2.4"));
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn retention_is_the_only_deletion_path(pool: PgPool) -> TestResult {
    let (owner, _) = owners(&pool).await?;
    let audit = PgAuditRepository::new(pool.clone());
    sqlx::query(
        "INSERT INTO security_audit (actor_id, occurred_at, event_type,outcome)
        VALUES ($1,now()-interval '32 days','backup.export','succeeded'),
               ($1,now()-interval '3 days','backup.export','failed')",
    )
    .bind(owner)
    .execute(&pool)
    .await?;
    for sql in [
        "UPDATE security_audit SET occurred_at = now()",
        "DELETE FROM security_audit",
        "TRUNCATE security_audit CASCADE",
    ] {
        assert!(sqlx::query(sql).execute(&pool).await.is_err());
    }
    assert!(audit.purge(0).await.is_err());
    assert_eq!(audit.purge(90).await?, 0);
    assert_eq!(audit.purge(30).await?, 1);
    assert!(
        sqlx::query("DELETE FROM security_audit")
            .execute(&pool)
            .await
            .is_err()
    );
    let page = audit.list(None, PaginationOptions::default()).await?;
    assert_eq!(page.total, 1);
    assert_eq!(page.items[0].outcome, "failed");
    Ok(())
}
