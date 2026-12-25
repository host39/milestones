use async_trait::async_trait;
use uuid::Uuid;

use crate::{
    DomainResult, Edit, Label, LabelAssignment, LabelScope, PaginatedResult, PaginationOptions,
    WorkScope,
};

#[async_trait]
pub trait LabelRepository: Send + Sync {
    async fn create(&self, owner: Uuid, label: &Label) -> DomainResult<()>;
    async fn get(&self, owner: Uuid, id: Uuid) -> DomainResult<Option<Label>>;
    async fn list(
        &self,
        owner: Uuid,
        scope: LabelScope,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Label>>;
    async fn available(
        &self,
        owner: Uuid,
        project_id: Uuid,
        used_only: bool,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Label>>;
    async fn save(&self, edit: Edit, label: &Label) -> DomainResult<()>;

    /// Resolve the live work path and the label's immutable scope under lock.
    async fn assign(&self, owner: Uuid, assignment: &LabelAssignment) -> DomainResult<()>;
    async fn assignments(
        &self,
        owner: Uuid,
        scope: WorkScope,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<LabelAssignment>>;
    async fn unassign(&self, scope: WorkScope, edit: Edit) -> DomainResult<()>;
}
