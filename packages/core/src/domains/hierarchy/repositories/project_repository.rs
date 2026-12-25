use async_trait::async_trait;
use jiff::Timestamp;
use uuid::Uuid;

use crate::{
    Activity, CopyPlan, DomainResult, Edit, PaginatedResult, PaginationOptions, ProjectCounts,
    ProjectFilter, ProjectHeader, ViewLayout, WeightedProgress,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProjectScope {
    All,
    Unassigned,
    Goal(Uuid),
    Goals(Vec<Uuid>),
    Projects(Vec<Uuid>),
}

/// Counts live top-level tasks. Overdue tasks are open and due before today in UTC.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProjectProgress {
    pub id: Uuid,
    pub done: u64,
    pub total: u64,
    pub overdue: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectProgressSample {
    pub day: String,
    pub done: u64,
    pub total: u64,
}

#[async_trait]
pub trait ProjectRepository: Send + Sync {
    async fn create(
        &self,
        owner: Uuid,
        project: &ProjectHeader,
        first: ViewLayout,
    ) -> DomainResult<()>;
    async fn copy(&self, plan: &CopyPlan) -> DomainResult<()>;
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
    async fn counts(
        &self,
        owner: Uuid,
        goal_id: Uuid,
        assistant: bool,
    ) -> DomainResult<ProjectCounts>;

    async fn assistant_excluded(&self, owner: Uuid, project: Uuid) -> DomainResult<Option<bool>>;
    async fn set_assistant_excluded(
        &self,
        owner: Uuid,
        project: Uuid,
        excluded: bool,
    ) -> DomainResult<Option<bool>>;

    /// Lists every live unarchived project the account can reach in ID order, including empty projects.
    async fn list_progress(
        &self,
        account: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<ProjectProgress>>;

    /// Returns None for a missing project and an empty list when it has no observations.
    async fn progress_history(
        &self,
        owner: Uuid,
        project: Uuid,
    ) -> DomainResult<Option<Vec<ProjectProgressSample>>>;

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
        confirm_sharing: bool,
    ) -> DomainResult<()> {
        self.save_checked(edit, previous_goal_id, project, confirm_sharing, None)
            .await
    }

    /// When undoing a creation, reject new content under the same lock as deletion.
    async fn save_checked(
        &self,
        edit: Edit,
        previous_goal_id: Option<Uuid>,
        project: &ProjectHeader,
        confirm_sharing: bool,
        unchanged_since: Option<Timestamp>,
    ) -> DomainResult<()>;
}
