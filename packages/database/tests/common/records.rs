use milestones_core::DomainResult;
use milestones_core::domains::sealed::{SealedRecord, SealedRepository};
use uuid::Uuid;

pub async fn space_records(
    repository: &impl SealedRepository,
    space: Uuid,
    after: i64,
    limit: u32,
) -> DomainResult<Vec<SealedRecord>> {
    Ok(repository
        .records(&[(space, after)], limit)
        .await?
        .pop()
        .map_or_else(Vec::new, |(_, records)| records))
}
