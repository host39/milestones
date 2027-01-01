mod common;
#[path = "common/vaults.rs"]
mod fixture;
#[path = "common/sealer.rs"]
mod fixture_keys;
#[path = "common/replacement.rs"]
mod replacement;

use milestones_core::PaginationOptions;
use milestones_core::domains::sealed::{BackupAudit, SealedRepository};
use milestones_database::repositories::{PgAuditRepository, PgSealedRepository};
use sqlx::PgPool;

use crate::common::{TestResult, owners};
use crate::fixture::vaults;
use crate::fixture_keys::sealer;
use crate::replacement::replace_private;

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn audit_reports_one_success_for_a_consumed_restore_preview(pool: PgPool) -> TestResult {
    let (auth, owner, other) = owners(&pool).await?;
    vaults(&pool, owner, other).await?;
    let records = PgSealedRepository::new(pool.clone(), auth, sealer(), None, 1024);
    let audit = PgAuditRepository::new(pool, sealer());
    let page = PaginationOptions::default();
    let peer = "2001:db8::42";
    let action = BackupAudit {
        peer: Some(peer.parse()?),
    };
    let preview = records.backup_position(owner).await?;
    replace_private(&records, owner, &preview, &[], action).await?;
    assert!(
        replace_private(&records, owner, &preview, &[], action)
            .await
            .is_err()
    );
    let committed = audit.list(Some("backup.restore"), page).await?;
    assert_eq!(committed.total, 1);
    let success = &committed.items[0];
    assert_eq!(success.actor_id, owner);
    assert_eq!(success.peer_address.as_deref(), Some(peer));
    assert_eq!(success.outcome, "succeeded");
    audit.failed_restore(owner, action).await;

    let events = audit
        .list(
            None,
            PaginationOptions {
                limit: 1,
                offset: 0,
            },
        )
        .await?;
    assert_eq!(events.total, 2);
    assert_eq!(events.items[0].actor_id, owner);
    assert_eq!(events.items[0].outcome, "failed");
    assert_eq!(events.items[0].peer_address.as_deref(), Some(peer));
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn retention_is_the_only_deletion_path(pool: PgPool) -> TestResult {
    let (_, owner, _) = owners(&pool).await?;
    let audit = PgAuditRepository::new(pool.clone(), sealer());
    sqlx::query(
        "INSERT INTO security_audit (actor_id, occurred_at, event_type,outcome)
        VALUES ($1,now()-interval '32 days','backup.restore','succeeded'),
               ($1,now()-interval '3 days','backup.restore','failed')",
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

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn operator_reseals_the_peer_without_rewriting_audit_metadata(pool: PgPool) -> TestResult {
    use milestones_database::operations::migrate;
    use milestones_database::repositories::AUDIT_PEER_FIELD;
    use rsauth::ports::{RandomTokens, TokenIssuer};
    use rsauth::testing::Fakes;
    use rsauth::{EncryptionConfig, SealedColumn};
    use sqlx::postgres::PgPoolOptions;
    use uuid::Uuid;

    migrate::prepare(&pool, true).await?;
    let owner = Uuid::now_v7();
    let peer = "2001:db8::abcd";
    PgAuditRepository::new(pool.clone(), sealer())
        .failed_restore(
            owner,
            BackupAudit {
                peer: Some(peer.parse()?),
            },
        )
        .await;
    let original: Vec<u8> = sqlx::query_scalar("SELECT peer_address FROM security_audit")
        .fetch_one(&pool)
        .await?;
    assert!(
        sqlx::query("UPDATE security_audit SET peer_address=peer_address")
            .execute(&pool)
            .await
            .is_err()
    );

    let connections = (*pool.connect_options())
        .clone()
        .options([("milestones.audit_reseal", "1")]);
    let operator = PgPoolOptions::new().connect_with(connections).await?;
    assert!(
        sqlx::query("UPDATE security_audit SET outcome='succeeded'")
            .execute(&operator)
            .await
            .is_err()
    );
    let next = RandomTokens.issue().0;
    let encryption = EncryptionConfig::new(next.expose())?.previous(Fakes::ENCRYPTION_KEY)?;
    let rotation = rsauth::sealer(&encryption, "milestones");
    let report = rsauth::reseal(
        &operator,
        &rotation,
        &[SealedColumn::of_account(AUDIT_PEER_FIELD, "id", "actor_id")],
    )
    .await?;
    assert!(report.finished());
    assert_eq!(report.resealed, 1);
    let sealed: Vec<u8> = sqlx::query_scalar("SELECT peer_address FROM security_audit")
        .fetch_one(&pool)
        .await?;
    assert_ne!(original, sealed);
    let current_only = EncryptionConfig::new(next.expose())?;
    let log = PgAuditRepository::new(pool, rsauth::sealer(&current_only, "milestones"))
        .list(None, PaginationOptions::default())
        .await?;
    assert_eq!(log.total, 1);
    assert_eq!(log.items[0].actor_id, owner);
    assert_eq!(log.items[0].outcome, "failed");
    assert_eq!(log.items[0].peer_address.as_deref(), Some(peer));
    Ok(())
}
