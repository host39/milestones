//! Place all live children using the owner's records, including independent direct shares.

use milestones_contracts::sealed::PlacedSpaceDto;
use milestones_core::domains::sealed::RecordKind;
use milestones_core::{Shared, clock};
use milestones_device::Store;
use rsauth::vault::Operation;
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
        self.space_of(self.account, target)
            .ok_or_else(Self::sharing_unavailable)?;
        let held = self
            .verified_group(target.id(), self.account)
            .ok_or_else(Self::sharing_unavailable)?;
        if held.header().is_some() {
            return Ok((vec![Operation::Add { group, people }], rows));
        }

        let mut inside = Vec::new();
        let mut moved = Vec::new();
        match target {
            Shared::Project(_) if held.parent().is_some() => {
                rows.spaces.push(self.placement(target, None));
            }
            Shared::Goal(id) => {
                for (project, parent) in store.owned(self.account) {
                    if parent != Some(id) {
                        continue;
                    }
                    let child = project.id().to_string();
                    let held = self
                        .verified_group(project.id(), self.account)
                        .ok_or_else(Self::sharing_unavailable)?;
                    if held.parent() == Some(group.as_str()) && held.header().is_none() {
                        inside.push(child);
                    } else if held.parent().is_none() && held.header().is_some() {
                        moved.push(Operation::Move {
                            group: child,
                            parent: Some(group.clone()),
                        });
                        rows.spaces.push(self.placement(project, Some(id)));
                    } else {
                        return Err(Self::sharing_unavailable());
                    }
                }
                if inside.len() + moved.len() > MAX_PLACEMENTS {
                    return Err(Fault::rule(
                        "This goal has too many projects to share. Move some of them to another goal first.",
                        "SHARING_TOO_LARGE",
                    ));
                }
            }
            Shared::Project(_) => {}
        }
        let mut operations = vec![Operation::Share {
            group,
            people,
            inside,
        }];
        operations.extend(moved);
        Ok((operations, rows))
    }

    pub(super) fn placements_pending(&self, store: &Store) -> Result<bool, Fault> {
        self.placement_plan(store, false)
            .map(|(_, rows)| !rows.spaces.is_empty())
    }

    pub(crate) async fn placements<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
    ) -> Result<Option<Publication>, Fault> {
        let (operations, rows) = self.placement_plan(store, api.0.hosted())?;
        self.publication(api, &operations, rows).await
    }

    pub(super) async fn settle_placements<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
    ) -> Result<bool, Fault> {
        let (operations, rows) = self.placement_plan(store, api.0.hosted())?;
        let another_batch = rows.spaces.len() == MAX_PLACEMENTS;
        let publication = self.publication(api, &operations, rows).await?;
        self.publish(api, store, Upload::Action, publication)
            .await?;
        Ok(another_batch)
    }

    fn placement_plan(&self, store: &Store, hosted: bool) -> Result<(Vec<Operation>, Rows), Fault> {
        let mut operations = Vec::new();
        let mut rows = Rows::default();
        let moves = store.pending_moves();

        for (target, goal) in store.owned(self.account) {
            let id = target.id();
            let kind = match target {
                Shared::Goal(_) => RecordKind::Goal,
                Shared::Project(_) => RecordKind::Project,
            };
            let pending = moves.iter().find(|item| item.project == id);
            let held = self.space_of(self.account, target);
            let already_saved =
                || held.is_some() || self.spaces.values().any(|space| space.has_record(kind, id));
            if hosted && pending.is_none_or(|item| item.task) && already_saved() {
                if held.is_none() && pending.is_some() {
                    return Err(Self::sharing_unavailable());
                }
                continue;
            }

            let unavailable = |id| {
                self.shut.contains_key(&id)
                    || self
                        .closed
                        .iter()
                        .any(|problem| problem.target.is_some_and(|target| target.id == id))
            };
            if unavailable(id) || goal.is_some_and(unavailable) {
                if pending.is_some() {
                    return Err(Self::sharing_unavailable());
                }
                continue;
            }
            let group_id = id.to_string();
            let group = self.groups.group(&group_id);
            let has_people = group.is_some_and(|group| group.header().is_some());
            let parent = goal.filter(|goal| {
                let goal_exists = self.space_of(self.account, Shared::Goal(*goal)).is_some()
                    || rows.spaces.iter().any(|space| space.target.id == *goal);
                let goal_has_people = self
                    .groups
                    .group(&goal.to_string())
                    .is_some_and(|group| group.header().is_some());
                goal_exists && (!has_people || goal_has_people)
            });
            let expected = parent.map(|id| id.to_string());
            let current = group.and_then(|group| group.parent());
            let placed = held.and_then(|held| held.info.target?.goal_id);
            if held.is_some() && current == expected.as_deref() && placed == parent {
                continue;
            }
            if rows.spaces.len() == MAX_PLACEMENTS {
                if pending.is_some_and(|item| item.task || already_saved()) {
                    return Err(Self::sharing_unavailable());
                }
                continue;
            }
            if hosted && held.is_some() {
                self.require_recovered()?;
                if self.has_unreadable() {
                    return Err(Self::sharing_unavailable());
                }
            }
            if [Some(id), parent, placed]
                .into_iter()
                .flatten()
                .any(|space| {
                    self.spaces
                        .get(&space)
                        .is_some_and(|held| self.writing(held).is_none())
                })
            {
                return Err(Self::sharing_unavailable());
            }
            if group.is_none() || current != expected.as_deref() {
                operations.push(self.place(target, parent));
            }
            rows.spaces.push(self.placement(target, parent));
        }
        Ok((operations, rows))
    }
}
