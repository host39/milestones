//! What only a server that can read the records does: it talks to a linked
//! Taskies server, and it removes files.

use async_trait::async_trait;
use jiff::Timestamp;
use milestones_core::domains::taskies::{LinkedTask, RecurrenceSummary, TaskiesDetails, TimeEntry};
use milestones_core::{
    AppLink, ChangeRepository, DomainResult, PaginatedResult, PaginationOptions,
};
use milestones_planning::attachments::Files;
use uuid::Uuid;

use crate::store::Store;

#[async_trait]
impl ChangeRepository for Store {
    async fn cursor(&self, _owner: Uuid) -> DomainResult<i64> {
        Ok(self.read(|data| data.cursor))
    }
}

pub(crate) struct NoTaskies;

#[async_trait]
impl TaskiesDetails for NoTaskies {
    async fn linked(
        &self,
        _owner: Uuid,
        _project: Uuid,
        _page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<LinkedTask>> {
        Ok(PaginatedResult {
            items: Vec::new(),
            total: 0,
        })
    }

    async fn time_links(
        &self,
        _owner: Uuid,
        _task: Uuid,
    ) -> DomainResult<Vec<(String, String, i32)>> {
        Ok(Vec::new())
    }

    async fn time_entries(
        &self,
        _owner: Uuid,
        _task: Uuid,
        _reference: &AppLink,
    ) -> DomainResult<Vec<TimeEntry>> {
        Ok(Vec::new())
    }

    async fn last_changes(
        &self,
        _owner: Uuid,
        _task: Uuid,
        _revision: i64,
    ) -> DomainResult<Vec<(String, String, Timestamp)>> {
        Ok(Vec::new())
    }

    async fn recurrence_summaries(
        &self,
        _owner: Uuid,
        _task: Uuid,
    ) -> DomainResult<Vec<(String, String, RecurrenceSummary)>> {
        Ok(Vec::new())
    }
}

/// The server removes a file once no record names it.
pub(crate) struct ServerRemoves;

#[async_trait]
impl Files for ServerRemoves {
    async fn remove(&self, _owner: Uuid, _file: Uuid) {}
}
