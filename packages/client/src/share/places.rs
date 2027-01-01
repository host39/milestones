//! Place all live children using the owner's records, including independent direct shares.

use std::collections::HashMap;

use milestones_contracts::sealed::PlacedSpaceDto;
use milestones_core::domains::sealed::RecordKind;
use milestones_core::{Shared, clock};
use milestones_device::Store;
use rsauth::vault::{Operation, VaultError};
use uuid::Uuid;

use crate::fault::Fault;
use crate::server::{Api, Server};
use crate::share::{Publication, Rows, target_dto};
use crate::state::State;
use crate::sync::Upload;

const MAX_PLACEMENTS: usize = 1000;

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
                if rows.spaces.len() >= MAX_PLACEMENTS {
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
        let (operations, rows) = self.placement_plan(store, api.0.hosted())?;
        self.publication(api, &operations, rows).await
    }

    /// Only automatic upkeep may create empty spaces ahead of the records. Read back
    /// each committed batch before planning the remaining placements.
    pub(super) async fn settle_placements<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
    ) -> Result<bool, Fault> {
        let (operations, mut rows) = self.placement_plan(store, api.0.hosted())?;
        if rows.spaces.len() > MAX_PLACEMENTS
            && self.ending.is_empty()
            && !api.0.hosted()
            && self.can_split_placements(store, &operations, &rows)
        {
            rows.spaces.truncate(MAX_PLACEMENTS);
            let changed = self
                .change(api, &operations[..MAX_PLACEMENTS], rows)
                .await?;
            self.behind |= changed;
            self.unplaced |= changed;
            return Ok(changed);
        }
        let publication = self.publication(api, &operations, rows).await?;
        self.publish(api, store, Upload::Action, publication)
            .await?;
        Ok(false)
    }

    fn can_split_placements(&self, store: &Store, operations: &[Operation], rows: &Rows) -> bool {
        // Moving an existing group can grant access to live records. Only split
        // new spaces whose records are already committed in the private space.
        if !store.pending_moves().is_empty()
            || !store.changed().is_empty()
            || self.require_recovered().is_err()
            || !self.closed.is_empty()
            || !self.shut.is_empty()
            || self.unreadable().next().is_some()
            || rows.spaces.iter().any(|place| {
                let id = place.target.id;
                self.spaces.contains_key(&id)
                    || !self.has_usable_private_record(RecordKind::Project, id)
            })
        {
            return false;
        }

        // Check the whole repair against the provider's child limit first.
        let mut children = HashMap::new();
        for (_, group) in self.groups.groups() {
            if let Some(parent) = group.parent() {
                *children.entry(parent).or_insert(0) += 1;
            }
        }
        operations.iter().all(|operation| {
            let Operation::Create {
                parent: Some(parent),
                ..
            } = operation
            else {
                return false;
            };
            let count = children.entry(parent.as_str()).or_insert(0);
            *count += 1;
            *count <= MAX_PLACEMENTS
        })
    }

    fn placement_plan(&self, store: &Store, hosted: bool) -> Result<(Vec<Operation>, Rows), Fault> {
        let mut operations = Vec::new();
        let mut rows = Rows::default();
        if self.owned().next().is_none() {
            return Ok((operations, rows));
        }
        let moves = store.pending_moves();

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
        Ok((operations, rows))
    }
}
