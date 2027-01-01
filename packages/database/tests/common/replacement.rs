use milestones_core::DomainResult;
use milestones_core::domains::sealed::{
    BackupAudit, BackupReplacement, SealedChange, SealedService,
};
use milestones_database::repositories::{PgSealedRepository, ReplacementLayout};
use uuid::Uuid;

/// These repository fixtures have no provider groups to change.
pub async fn replace_private(
    records: &PgSealedRepository,
    account: Uuid,
    expected: &BackupReplacement,
    changes: &[SealedChange],
    audit: BackupAudit,
) -> DomainResult<()> {
    SealedService::check_replacement(account, expected, changes, &[])?;
    let mut tx = records.begin_sharing_write().await?;
    records
        .replace_sharing_snapshot(
            &mut tx,
            account,
            expected,
            changes,
            audit,
            ReplacementLayout::default(),
        )
        .await?;
    PgSealedRepository::commit_sharing_write(tx).await
}
