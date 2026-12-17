use async_trait::async_trait;
use uuid::Uuid;

use crate::{
    DomainResult, Edit, FieldChange, NewField, PaginatedResult, PaginationOptions, ProjectField,
};

#[async_trait]
pub trait FieldRepository: Send + Sync {
    async fn list(
        &self,
        owner: Uuid,
        project: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<ProjectField>>;
    async fn get(&self, owner: Uuid, project: Uuid, id: Uuid)
    -> DomainResult<Option<ProjectField>>;
    async fn create(&self, edit: Edit, input: NewField) -> DomainResult<ProjectField>;
    async fn change(
        &self,
        project: Uuid,
        edit: Edit,
        change: FieldChange,
    ) -> DomainResult<ProjectField>;
}
