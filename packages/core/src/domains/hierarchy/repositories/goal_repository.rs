use async_trait::async_trait;
use jiff::Timestamp;
use uuid::Uuid;

use crate::{Activity, DomainResult, Edit, Goal, GoalFilter, PaginatedResult, PaginationOptions};

/// Only activity reads include tombstones. Every operation is scoped to the authorized owner's namespace.
#[async_trait]
pub trait GoalRepository: Send + Sync {
    async fn create(&self, owner: Uuid, goal: &Goal) -> DomainResult<()>;
    async fn get(&self, owner: Uuid, id: Uuid) -> DomainResult<Option<Goal>>;
    async fn activity(
        &self,
        owner: Uuid,
        id: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Activity>>;
    async fn list(
        &self,
        owner: Uuid,
        filter: &GoalFilter,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Goal>>;

    /// Persist exactly one revision after the supplied precondition. When the new revision
    /// is a tombstone, detach the owner's live projects in the same transaction.
    async fn save(&self, edit: Edit, goal: &Goal) -> DomainResult<()> {
        self.save_checked(edit, goal, None).await
    }

    /// When undoing a creation, reject new content under the same lock as deletion.
    async fn save_checked(
        &self,
        edit: Edit,
        goal: &Goal,
        unchanged_since: Option<Timestamp>,
    ) -> DomainResult<()>;
}
