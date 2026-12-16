use async_trait::async_trait;
use uuid::Uuid;

use crate::{Attachment, DomainResult, Edit, PaginatedResult, PaginationOptions, WorkScope};

/// Attachment writes validate the live path under the same lock used by hierarchy deletion.
#[async_trait]
pub trait AttachmentRepository: Send + Sync {
    async fn create(&self, owner: Uuid, scope: WorkScope, item: &Attachment) -> DomainResult<()>;
    async fn get(
        &self,
        owner: Uuid,
        scope: WorkScope,
        id: Uuid,
    ) -> DomainResult<Option<Attachment>>;
    async fn list(
        &self,
        owner: Uuid,
        scope: WorkScope,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Attachment>>;
    async fn save(&self, scope: WorkScope, edit: Edit, item: &Attachment) -> DomainResult<()>;
}
