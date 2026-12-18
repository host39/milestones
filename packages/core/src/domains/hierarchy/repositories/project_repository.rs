use async_trait::async_trait;
use uuid::Uuid;

use crate::{
    Activity, DomainResult, Edit, PaginatedResult, PaginationOptions, ProjectCounts, ProjectFilter,
    ProjectHeader, ViewLayout, WeightedProgress,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProjectScope {
    All,
    Unassigned,
    Goal(Uuid),
    Goals(Vec<Uuid>),
}

#[async_trait]
pub trait ProjectRepository: Send + Sync {
    async fn create(
        &self,
        owner: Uuid,
        project: &ProjectHeader,
        first: ViewLayout,
    ) -> DomainResult<()>;
    async fn get(&self, owner: Uuid, id: Uuid) -> DomainResult<Option<ProjectHeader>>;
    async fn activity(
        &self,
        owner: Uuid,
        id: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Activity>>;

    async fn list(
        &self,
        owner: Uuid,
        scope: ProjectScope,
        archived: bool,
        filter: &ProjectFilter,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<ProjectHeader>>;
    async fn counts(&self, owner: Uuid, goal_id: Uuid) -> DomainResult<ProjectCounts>;

    /// Returns None for a live project with no positive task estimates.
    async fn weighted_progress(
        &self,
        owner: Uuid,
        id: Uuid,
    ) -> DomainResult<Option<WeightedProgress>>;

    /// Verify both parents and the old revision under lock. On deletion, tombstone the
    /// project's live views, tasks and subtasks before committing any of these changes.
    async fn save(
        &self,
        edit: Edit,
        previous_goal_id: Option<Uuid>,
        project: &ProjectHeader,
    ) -> DomainResult<()>;
}
