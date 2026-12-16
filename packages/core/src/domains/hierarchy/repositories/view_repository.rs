use async_trait::async_trait;
use uuid::Uuid;

use crate::{
    DomainResult, Edit, NewView, PaginatedResult, PaginationOptions, ProjectView, ViewChange,
};

#[async_trait]
pub trait ViewRepository: Send + Sync {
    async fn list(
        &self,
        owner: Uuid,
        project: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<ProjectView>>;
    async fn get(&self, owner: Uuid, project: Uuid, id: Uuid) -> DomainResult<Option<ProjectView>>;
    async fn create(
        &self,
        edit: Edit,
        id: Option<Uuid>,
        input: NewView,
    ) -> DomainResult<ProjectView>;
    async fn change(
        &self,
        project: Uuid,
        edit: Edit,
        change: ViewChange,
    ) -> DomainResult<ProjectView>;
}
