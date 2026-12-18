use async_trait::async_trait;
use uuid::Uuid;

use crate::{Attachment, AttachmentScope, DomainResult, Edit, PaginatedResult, PaginationOptions};

/// Attachment writes validate the live path under the same lock used by hierarchy deletion.
#[async_trait]
pub trait AttachmentRepository: Send + Sync {
    async fn create(
        &self,
        owner: Uuid,
        scope: AttachmentScope,
        item: &Attachment,
    ) -> DomainResult<()>;
    async fn get(
        &self,
        owner: Uuid,
        scope: AttachmentScope,
        id: Uuid,
    ) -> DomainResult<Option<Attachment>>;
    async fn list(
        &self,
        owner: Uuid,
        scope: AttachmentScope,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Attachment>>;
    async fn save(&self, scope: AttachmentScope, edit: Edit, item: &Attachment)
    -> DomainResult<()>;
}
