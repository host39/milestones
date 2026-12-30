//! Place all live children using the owner's records, including independent direct shares.

use milestones_contracts::sealed::PlacedSpaceDto;
use milestones_core::{Shared, clock};
use milestones_device::Store;
use rsauth::vault::{Operation, VaultError};
use uuid::Uuid;

use crate::fault::Fault;
use crate::server::{Api, Server};
use crate::share::{Publication, Rows, target_dto};
use crate::state::State;

impl State {
    fn placement(&self, target: Shared, goal: Option<Uuid>) -> PlacedSpaceDto {
        let history = self
            .spaces
            .get(&target.id())
            .map_or_else(clock::identifier, |held| held.info.history);
        PlacedSpaceDto {
            target: target_dto(target, goal),
            history,
        }
    }

    fn place(&self, target: Shared, goal: Option<Uuid>) -> Operation {
        let group = target.id().to_string();
        let parent = goal.map(|id| id.to_string());
        if self.groups.group(&group).is_some() {
            Operation::Move { group, parent }
        } else {
            Operation::Create { group, parent }
        }
    }

    pub(super) fn invite_plan(
        &self,
        store: &Store,
        target: Shared,
        account: Uuid,
    ) -> Result<(Vec<Operation>, Rows), Fault> {
        let group = target.id().to_string();
        let people = vec![account.to_string()];
        let mut rows = Rows::default();
        if self.space_of(self.account, target).is_some() {
            return Ok((vec![Operation::Add { group, people }], rows));
        }
        let owned = store.owned(self.account);
        let goal = owned
            .iter()
            .find(|(item, _)| *item == target)
            .ok_or(VaultError::Seal)?
            .1
            .filter(|goal| self.space_of(self.account, Shared::Goal(*goal)).is_some());
        let mut operations = vec![self.place(target, goal)];
        rows.spaces.push(self.placement(target, goal));
        let shared = goal.is_some()
            || self
                .groups
                .group(&group)
                .is_some_and(|group| group.header().is_some());
        let mut inside = Vec::new();
        let mut moved = Vec::new();
        if let Shared::Goal(id) = target {
            for (project, parent) in owned {
                if parent != Some(id) {
                    continue;
                }
                if rows.spaces.len() >= 1000 {
                    return Err(Fault::rule(
                        "This goal has too many projects to share. Move some of them to another goal first.",
                        "SHARING_TOO_LARGE",
                    ));
                }
                let child = project.id().to_string();
                let operation = self.place(project, parent);
                if shared
                    || self
                        .groups
                        .group(&child)
                        .is_some_and(|group| group.header().is_some())
                {
                    moved.push(operation);
                } else {
                    inside.push(child);
                    operations.push(operation);
                }
                rows.spaces.push(self.placement(project, parent));
            }
        }
        operations.push(if shared {
            Operation::Add { group, people }
        } else {
            Operation::Share {
                group,
                people,
                inside,
            }
        });
        operations.extend(moved);
        Ok((operations, rows))
    }

    pub(crate) async fn placements<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
    ) -> Result<Option<Publication>, Fault> {
        if self.owned().next().is_none() {
            return Ok(None);
        }
        let mut operations = Vec::new();
        let mut rows = Rows::default();
        let moves = store.pending_moves();
        let hosted = api.0.hosted();

        for (target, goal) in store.owned(self.account) {
            let Shared::Project(id) = target else {
                continue;
            };
            let pending = moves.iter().find(|item| item.project == id);
            if hosted && pending.is_none() {
                continue;
            }
            if self.shut.contains_key(&id) || goal.is_some_and(|goal| self.shut.contains_key(&goal))
            {
                if pending.is_some() {
                    return Err(Self::sharing_unavailable());
                }
                continue;
            }
            let parent =
                goal.filter(|goal| self.space_of(self.account, Shared::Goal(*goal)).is_some());
            let previous = self
                .space_of(self.account, target)
                .and_then(|held| held.info.target?.goal_id);
            if previous == parent {
                continue;
            }
            if hosted {
                self.require_recovered()?;
                if pending.is_some_and(|item| item.task)
                    || self.has_unreadable()
                    || [Some(id), previous, parent]
                        .into_iter()
                        .flatten()
                        .any(|place| {
                            self.shut.contains_key(&place)
                                || self.closed.iter().any(|problem| {
                                    problem.target.is_some_and(|target| target.id == place)
                                })
                                || self
                                    .spaces
                                    .get(&place)
                                    .is_some_and(|held| self.writing(held).is_none())
                        })
                {
                    return Err(Self::sharing_unavailable());
                }
            }
            operations.push(self.place(target, parent));
            rows.spaces.push(self.placement(target, parent));
        }
        self.publication(api, &operations, rows).await
    }
}
