//! Run each peer operation against the snapshot that supplied its public feed positions.

use milestones_core::domains::taskies::{SyncPage, TaskiesFeed};
use milestones_core::{AppLink, DomainError, DomainResult, stale};
use milestones_device::{TaskiesChange, TaskiesOutcome, TaskiesScope};

use crate::state::State;
use crate::sync::Upload;
use crate::{Engine, Fault, Server};

impl State {
    fn check_feed(&self, feed: &TaskiesFeed) -> DomainResult<()> {
        if self.went_back || !self.closed.is_empty() || self.unreadable().next().is_some() {
            return Err(DomainError::business_rule(
                "Open the account on a device and finish recovering its records first.",
                "TASKIES_LINK_UNAVAILABLE",
            ));
        }
        let mut owned = self
            .spaces
            .values()
            .filter(|held| held.info.owner.id == self.account);
        if owned.clone().count() != feed.spaces.len()
            || owned.any(|held| {
                feed.spaces.get(&held.info.id) != Some(&(held.info.history, held.info.seq))
            })
        {
            return Err(stale());
        }
        Ok(())
    }
}

impl<S: Server> Engine<S> {
    pub fn taskies_read(&self, scope: TaskiesScope, deletion: Option<&AppLink>) -> TaskiesOutcome {
        self.store.taskies_read(self.account(), scope, deletion)
    }

    pub async fn taskies_write(
        &self,
        after: i64,
        feed: &TaskiesFeed,
        change: &TaskiesChange,
    ) -> Result<TaskiesOutcome, Fault> {
        let mut state = self.lock().await;
        self.commit_in(&mut state, Upload::Action, async |state| {
            state.check_feed(feed)?;
            Ok(self
                .store
                .taskies_write(self.account(), after, feed, change)?)
        })
        .await
    }

    pub async fn taskies_response(
        &self,
        after: i64,
        feed: &TaskiesFeed,
        outcome: TaskiesOutcome,
    ) -> DomainResult<SyncPage> {
        let state = self.lock().await;
        state.check_feed(feed)?;
        self.store
            .taskies_response(self.account(), after, feed, outcome)
    }
}
