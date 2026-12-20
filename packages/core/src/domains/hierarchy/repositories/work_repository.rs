use async_trait::async_trait;
use jiff::Timestamp;
use uuid::Uuid;

use crate::{
    Activity, AppLinks, DomainResult, Edit, LinkChange, PaginatedResult, PaginationOptions,
    Progress, SharedTaskChange, SharedTaskEdit, TaskBatch, TaskFilter, VersionedSharedTask,
    WorkHeader, WorkParent, WorkScope,
};

#[derive(Clone, Copy, Debug)]
pub enum PlanningScope<'a> {
    Open,
    Selected {
        projects: &'a [Uuid],
        goals: &'a [Uuid],
    },
}

#[derive(Clone, Copy)]
pub enum CommentAccess {
    Owner,
    Shared,
}

#[derive(Clone, Copy)]
pub struct CommentScope {
    pub actor: Uuid,
    pub project: Uuid,
    pub task: Uuid,
    pub access: CommentAccess,
}

pub struct TaskComment {
    pub id: Uuid,
    pub author: Uuid,
    pub body: String,
    pub created_at: Timestamp,
}

#[derive(Clone, Copy)]
pub struct AssignmentScope {
    pub owner: Uuid,
    pub project: Uuid,
    pub task: Uuid,
}

pub struct TaskAssignment {
    pub assignee: Option<Uuid>,
    pub candidates: PaginatedResult<Uuid>,
}

/// Reads and writes are bound to one owner and one sibling set. A transaction locks
/// the live project before its tasks and applies all derived revisions together.
#[async_trait]
pub trait WorkRepository: Send + Sync {
    async fn create(
        &self,
        parent: WorkParent,
        parent_edit: Edit,
        item: &WorkHeader,
    ) -> DomainResult<()>;
    async fn get(
        &self,
        owner: Uuid,
        parent: WorkParent,
        id: Uuid,
    ) -> DomainResult<Option<WorkHeader>>;
    async fn lookup(&self, owner: Uuid, id: Uuid)
    -> DomainResult<Option<(WorkParent, WorkHeader)>>;
    async fn links(&self, owner: Uuid, scope: WorkScope) -> DomainResult<(i64, AppLinks)>;
    async fn change_link(
        &self,
        parent: WorkParent,
        edit: Edit,
        change: LinkChange,
    ) -> DomainResult<i64>;
    async fn activity(
        &self,
        owner: Uuid,
        scope: WorkScope,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Activity>>;
    async fn list(
        &self,
        owner: Uuid,
        parent: WorkParent,
        filter: TaskFilter,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<WorkHeader>>;
    async fn planning_tasks(
        &self,
        owner: Uuid,
        scope: PlanningScope<'_>,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<(WorkParent, WorkHeader)>>;
    async fn progress(&self, owner: Uuid, parent: WorkParent) -> DomainResult<Progress>;
    async fn patch_tasks(&self, project: Uuid, batch: TaskBatch) -> DomainResult<Vec<WorkHeader>>;
    async fn save(&self, parent: WorkParent, edit: Edit, item: &WorkHeader) -> DomainResult<()>;
    async fn update_shared_task(
        &self,
        edit: SharedTaskEdit,
        change: SharedTaskChange,
    ) -> DomainResult<VersionedSharedTask>;
    async fn list_comments(
        &self,
        scope: CommentScope,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<TaskComment>>;
    async fn post_comment(&self, scope: CommentScope, comment: &TaskComment) -> DomainResult<()>;
    async fn task_assignment(
        &self,
        scope: AssignmentScope,
        page: PaginationOptions,
    ) -> DomainResult<TaskAssignment>;
    async fn require_assignee(&self, scope: AssignmentScope, assignee: Uuid) -> DomainResult<()>;
    async fn set_assignee(
        &self,
        scope: AssignmentScope,
        assignee: Option<Uuid>,
    ) -> DomainResult<()>;
}
