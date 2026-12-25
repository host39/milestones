use async_trait::async_trait;
use uuid::Uuid;

use crate::{
    Dependency, DependencyScheduleWarning, DependencyScope, DomainResult, Edit, PaginatedResult,
    PaginationOptions, Record,
};

/// Resolve live endpoints and validate against the owner's graph in the same
/// transaction as the write. Concurrent edits must never validate in isolation.
#[async_trait]
pub trait DependencyRepository: Send + Sync {
    async fn create(
        &self,
        owner: Uuid,
        record: Record,
        blocker: DependencyScope,
        blocked: DependencyScope,
    ) -> DomainResult<Dependency>;
    async fn get(&self, owner: Uuid, id: Uuid) -> DomainResult<Option<Dependency>>;
    async fn list(
        &self,
        owner: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Dependency>>;
    async fn project_task_dependencies(
        &self,
        owner: Uuid,
        project: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Dependency>>;
    async fn schedule_warnings(
        &self,
        owner: Uuid,
        projects: Option<&[Uuid]>,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<DependencyScheduleWarning>>;
    async fn update(
        &self,
        edit: Edit,
        blocker: DependencyScope,
        blocked: DependencyScope,
    ) -> DomainResult<Dependency>;
    async fn delete(&self, edit: Edit) -> DomainResult<()>;
}
