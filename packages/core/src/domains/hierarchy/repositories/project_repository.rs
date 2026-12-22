use async_trait::async_trait;
use uuid::Uuid;

use crate::{
    Activity, DomainResult, Edit, PaginatedResult, PaginationOptions, Priority, ProjectCounts,
    ProjectFilter, ProjectHeader, ProjectStatus, Schedule, TaskStatus, ViewLayout,
    WeightedProgress, WorkHeader,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProjectScope {
    All,
    Unassigned,
    Goal(Uuid),
    Goals(Vec<Uuid>),
}

pub struct SharedProject {
    pub id: Uuid,
    pub title: String,
    pub description: String,
    pub status: ProjectStatus,
    pub schedule: Schedule,
}

pub struct SharedTask {
    pub id: Uuid,
    pub title: String,
    pub status: TaskStatus,
    pub priority: Priority,
    pub schedule: Schedule,
    pub assignee: Option<Uuid>,
}

pub struct VersionedSharedTask {
    pub task: SharedTask,
    pub revision: i64,
}

impl From<&WorkHeader> for VersionedSharedTask {
    fn from(item: &WorkHeader) -> Self {
        let fields = item.fields();
        Self {
            task: SharedTask {
                id: item.id(),
                title: fields.title.clone(),
                status: item.status(),
                priority: fields.details.priority,
                schedule: fields.details.schedule,
                assignee: None,
            },
            revision: item.record().revision(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ProjectGrant {
    Summary,
    ReadTasks,
    WriteTasks,
}

pub struct ProjectReader {
    pub id: Uuid,
    pub read_tasks: bool,
    pub write_tasks: bool,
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
    async fn get(&self, owner: Uuid, id: Uuid) -> DomainResult<Option<ProjectHeader>>;
    async fn shared(&self, reader: Uuid, id: Uuid) -> DomainResult<Option<SharedProject>>;
    async fn list_shared(
        &self,
        reader: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<SharedProject>>;
    async fn list_shared_tasks(
        &self,
        reader: Uuid,
        project: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<(PaginatedResult<SharedTask>, bool)>;
    async fn shared_task_for_editing(
        &self,
        actor: Uuid,
        project: Uuid,
        task: Uuid,
    ) -> DomainResult<VersionedSharedTask>;
    async fn list_readers(
        &self,
        owner: Uuid,
        project: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<ProjectReader>>;
    async fn grant_read(
        &self,
        owner: Uuid,
        project: Uuid,
        reader: Uuid,
        grant: ProjectGrant,
    ) -> DomainResult<()>;
    async fn revoke_read(&self, owner: Uuid, project: Uuid, reader: Uuid) -> DomainResult<()>;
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

    /// Lists every live unarchived project in ID order, including empty projects.
    async fn list_progress(
        &self,
        owner: Uuid,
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
    ) -> DomainResult<()>;
}
