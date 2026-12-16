use async_trait::async_trait;
use uuid::Uuid;

use crate::{
    DomainResult, Edit, NewView, PaginatedResult, PaginationOptions, ProjectView, TaskFilter,
    TaskMove, ViewChange, WorkHeader,
};

#[async_trait]
pub trait ViewRepository: Send + Sync {
    async fn tasks(
        &self,
        owner: Uuid,
        project: Uuid,
        view: Uuid,
        filter: &TaskFilter,
        page: PaginationOptions,
    ) -> DomainResult<(i64, PaginatedResult<WorkHeader>)>;
    async fn move_task(
        &self,
        project: Uuid,
        edit: Edit,
        movement: TaskMove,
    ) -> DomainResult<ProjectView>;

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
