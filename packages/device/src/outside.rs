//! Other ports for the device store.

use async_trait::async_trait;
use milestones_core::{ChangeRepository, DomainResult};
use milestones_planning::attachments::Files;
use uuid::Uuid;

use crate::store::Store;

#[async_trait]
impl ChangeRepository for Store {
    async fn cursor(&self, _owner: Uuid) -> DomainResult<i64> {
        Ok(self.read(|data| data.cursor))
    }
}

/// The server removes a file once no record names it.
pub(crate) struct ServerRemoves;

#[async_trait]
impl Files for ServerRemoves {
    async fn remove(&self, _owner: Uuid, _file: Uuid) {}
}
