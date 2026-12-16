use async_trait::async_trait;
use uuid::Uuid;

use crate::{DomainResult, Edit, Goal, GoalActivity, PaginatedResult, PaginationOptions};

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
    ) -> DomainResult<PaginatedResult<GoalActivity>>;
    async fn list(
        &self,
        owner: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Goal>>;

    /// Persist exactly one revision after the supplied precondition. When the new revision
    /// is a tombstone, detach the owner's live projects in the same transaction.
    async fn save(&self, edit: Edit, goal: &Goal) -> DomainResult<()>;
}
