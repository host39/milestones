use std::sync::Arc;

use jiff::Timestamp;
use uuid::Uuid;

use crate::domains::hierarchy::services::instant;
use crate::{
    Dependency, DependencyRepository, DependencyScheduleWarning, DependencyScope, DomainError,
    DomainResult, Edit, PaginatedResult, PaginationOptions, Record,
};

pub struct DependencyService {
    dependencies: Arc<dyn DependencyRepository>,
}

impl DependencyService {
    pub fn new(dependencies: Arc<dyn DependencyRepository>) -> Self {
        Self { dependencies }
    }

    pub async fn create(
        &self,
        owner: Uuid,
        blocker: DependencyScope,
        blocked: DependencyScope,
        client_id: Option<Uuid>,
        at: Timestamp,
    ) -> DomainResult<Dependency> {
        let record = Record::new(owner, client_id, instant(at)?)?;
        self.dependencies
            .create(owner, record, blocker, blocked)
            .await
    }

    pub async fn get(&self, owner: Uuid, id: Uuid) -> DomainResult<Dependency> {
        self.dependencies
            .get(owner, id)
            .await?
            .ok_or_else(|| DomainError::not_found("Dependency", id.to_string()))
    }

    pub async fn list(
        &self,
        owner: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Dependency>> {
        self.dependencies.list(owner, page).await
    }

    pub async fn project_task_dependencies(
        &self,
        owner: Uuid,
        project: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Dependency>> {
        self.dependencies
            .project_task_dependencies(owner, project, page)
            .await
    }

    pub async fn schedule_warnings(
        &self,
        owner: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<DependencyScheduleWarning>> {
        self.dependencies.schedule_warnings(owner, None, page).await
    }

    pub async fn project_schedule_warnings(
        &self,
        owner: Uuid,
        projects: &[Uuid],
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<DependencyScheduleWarning>> {
        self.dependencies
            .schedule_warnings(owner, Some(projects), page)
            .await
    }

    pub async fn update(
        &self,
        edit: Edit,
        blocker: DependencyScope,
        blocked: DependencyScope,
    ) -> DomainResult<Dependency> {
        let edit = Edit {
            at: instant(edit.at)?,
            ..edit
        };
        self.dependencies.update(edit, blocker, blocked).await
    }

    pub async fn delete(&self, edit: Edit) -> DomainResult<()> {
        self.dependencies
            .delete(Edit {
                at: instant(edit.at)?,
                ..edit
            })
            .await
    }
}
