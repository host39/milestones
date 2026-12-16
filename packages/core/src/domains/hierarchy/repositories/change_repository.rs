use async_trait::async_trait;
use uuid::Uuid;

use crate::DomainResult;

#[async_trait]
pub trait ChangeRepository: Send + Sync {
    /// Zero before the first committed planning record. A single mutation can
    /// advance multiple records, so compare cursors for equality only.
    async fn cursor(&self, owner: Uuid) -> DomainResult<i64>;
}
