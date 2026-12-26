use async_trait::async_trait;
use jiff::{Timestamp, civil::Date};
use uuid::Uuid;

use crate::{
    Activity, AppLinks, DomainError, DomainResult, Edit, LinkChange, PaginatedResult,
    PaginationOptions, Progress, TaskBatch, TaskFilter, WorkHeader, WorkParent, WorkScope,
};

/// Applied to unfinished tasks in approved projects before ordering and pagination.
#[derive(Clone, Copy, Debug)]
pub enum OpenTaskFilter {
    All,
    /// A due date in the half-open interval. No lower bound includes all earlier dates.
    Due {
        from: Option<Date>,
        before: Date,
    },
    /// A live, unfinished predecessor must also be in an approved project.
    Blocked,
}

#[derive(Clone, Copy, Debug)]
pub enum PlanningScope<'a> {
    /// Open tasks in every project the account can reach.
    Open,
    /// Those of `Open` that the account works on, or on an open subtask of.
    Assigned,
    /// Open tasks in the account's own projects, limited to the approved set.
    OwnOpen {
        projects: &'a [Uuid],
        filter: OpenTaskFilter,
    },
    /// Every task in the selected projects the account can reach.
    Selected {
        projects: &'a [Uuid],
        goals: &'a [Uuid],
    },
}

#[derive(Clone, Copy)]
pub struct CommentScope {
    pub owner: Uuid,
    pub project: Uuid,
    pub task: Uuid,
}

impl CommentScope {
    /// Check the author from the stored comment, after checking the actor can still edit.
    pub fn require_removal(self, actor: Uuid, author: Uuid) -> DomainResult<()> {
        if actor == self.owner || actor == author {
            return Ok(());
        }
        Err(DomainError::forbidden(
            "Only the author or project owner can delete a comment.",
        ))
    }
}

pub struct TaskComment {
    pub id: Uuid,
    pub author: Uuid,
    pub body: String,
    pub created_at: Timestamp,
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
        account: Uuid,
        scope: PlanningScope<'_>,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<(WorkParent, WorkHeader)>>;
    async fn progress(&self, owner: Uuid, parent: WorkParent) -> DomainResult<Progress>;
    async fn patch_tasks(&self, project: Uuid, batch: TaskBatch) -> DomainResult<Vec<WorkHeader>>;
    async fn save(&self, parent: WorkParent, edit: Edit, item: &WorkHeader) -> DomainResult<()> {
        self.save_checked(parent, edit, item, None).await
    }

    /// When undoing a creation, reject new content under the same lock as deletion.
    async fn save_checked(
        &self,
        parent: WorkParent,
        edit: Edit,
        item: &WorkHeader,
        unchanged_since: Option<Timestamp>,
    ) -> DomainResult<()>;
    /// Moves a task with its subtasks, comments, files, links, dependencies and shared labels to
    /// another project of the owner. What belongs to the first project stays behind: labels and
    /// field values of the project, places in its views, and people who cannot open the new one.
    async fn relocate(
        &self,
        source: Uuid,
        target: Uuid,
        edit: Edit,
        confirm_sharing: bool,
    ) -> DomainResult<WorkHeader>;
    async fn list_comments(
        &self,
        scope: CommentScope,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<TaskComment>>;
    async fn post_comment(&self, scope: CommentScope, comment: &TaskComment) -> DomainResult<()>;
    async fn delete_comment(&self, scope: CommentScope, actor: Uuid, id: Uuid) -> DomainResult<()>;
    /// Replaces who works on a task or subtask. Everyone must have access to the project.
    async fn assign(
        &self,
        parent: WorkParent,
        edit: Edit,
        assignees: &[Uuid],
    ) -> DomainResult<WorkHeader>;
}
