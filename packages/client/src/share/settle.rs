//! Keep owned projects in the right groups, renew due keys, and end deleted spaces.

use milestones_contracts::sealed::SpacePositionDto;
use milestones_core::Shared;
use milestones_device::Store;
use rsauth::vault::{Access, Familiarity, Operation};
use uuid::Uuid;

use crate::fault::Fault;
use crate::keys::people;
use crate::problem::Problem;
use crate::server::{Api, Server};
use crate::share::{Rows, target_dto, title};
use crate::state::State;
use crate::sync::{Upload, shared};

impl State {
    pub(crate) fn note_unfinished(&mut self) {
        if !self
            .waiting
            .iter()
            .any(|problem| problem.code == "UNFINISHED")
        {
            self.waiting.push(Problem::unfinished());
        }
    }

    /// Sends upkeep that nobody asked for. When something in it cannot be written, such as a record
    /// that an editor made too large, nothing of it is kept and the person can repair the cause.
    /// Answers whether it was sent.
    pub(crate) async fn push_apart<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
        upload: Upload<'_>,
    ) -> Result<bool, Fault> {
        if let Err(fault) = self.push(api, store, upload).await {
            self.handle_upkeep_refusal(store, fault)?;
            return Ok(false);
        }
        Ok(true)
    }

    fn handle_upkeep_refusal(&mut self, store: &Store, fault: Fault) -> Result<(), Fault> {
        if !fault.is_refusal() {
            return Err(fault);
        }
        tracing::warn!(code = fault.code(), "client.upkeep.refused");
        store.revert();
        self.note_unfinished();
        Ok(())
    }

    pub(crate) async fn renew<S: Server>(&mut self, api: &Api<'_, S>) -> Result<(), Fault> {
        self.waiting.clear();
        // A successful plan normally clears at least one group. Bound retries
        // if the directory keeps returning inconsistent keys.
        for _ in 0..=self.groups.groups().count() {
            let operations = self.groups.chores(self.caller(), &self.circle.trust)?;
            if operations.is_empty() {
                return Ok(());
            }
            match self.change(api, &operations, Rows::default()).await {
                Ok(true) => {}
                Err(error) if error.is_behind() => return Err(error),
                Err(error) if !error.is_refusal() && !matches!(error, Fault::Vault(_)) => {
                    return Err(error);
                }
                _ => break,
            }
        }
        self.note_unfinished();
        Ok(())
    }

    pub async fn settle<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
    ) -> Result<bool, Fault> {
        if self.owned().next().is_none() {
            return Ok(false);
        }
        match self.settle_once(api, store).await {
            Err(error)
                if !error.is_behind()
                    && (error.is_refusal() || matches!(error, Fault::Vault(_))) =>
            {
                tracing::warn!(code = error.code(), "client.sharing.unfinished");
                store.revert();
                self.note_unfinished();
                Ok(false)
            }
            result => result,
        }
    }

    async fn settle_once<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
    ) -> Result<bool, Fault> {
        let deleted: Vec<_> = self
            .owned()
            .filter_map(|held| {
                let target = shared(held.info.target?);
                store
                    .is_deleted(self.account, target)
                    .then_some(held.info.id)
            })
            .collect();
        self.ending.extend(deleted.iter().copied());
        if !deleted.is_empty() {
            self.show_spaces(store);
        }
        match self.settle_placements(api, store).await {
            Ok(true) => return Ok(true),
            Ok(false) => {}
            Err(fault) => {
                self.handle_upkeep_refusal(store, fault)?;
                self.ending.clear();
                self.show_spaces(store);
                return Ok(false);
            }
        }
        if self.end_spaces(api, deleted).await? || self.missing_keys(api, store).await? {
            return Ok(true);
        }
        for (project, count) in
            store.unassign_departed(self.account, milestones_core::clock::now())?
        {
            let target = target_dto(Shared::Project(project), None);
            self.waiting
                .push(Problem::assignments(target, title(store, target)?, count));
        }
        self.push_apart(api, store, Upload::Action).await?;
        Ok(false)
    }

    async fn end_spaces<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        mut deleted: Vec<Uuid>,
    ) -> Result<bool, Fault> {
        deleted.retain(|id| {
            self.spaces
                .get(id)
                .is_some_and(|held| !held.has_live_records())
        });
        if deleted.is_empty() {
            return Ok(false);
        }
        // Retiring a shared child detaches it before its parent can end.
        deleted.sort_by_key(|id| {
            self.groups
                .group(&id.to_string())
                .is_none_or(|group| group.parent().is_none())
        });
        deleted.truncate(1000);
        let mut operations = Vec::new();
        let mut rows = Rows::default();
        for id in &deleted {
            let info = &self.spaces[id].info;
            rows.ended.push(SpacePositionDto {
                id: *id,
                history: info.history,
                seq: info.seq,
            });
            operations.push(Operation::Delete {
                group: id.to_string(),
            });
        }
        self.change(api, &operations, rows).await?;
        for id in deleted {
            self.ending.remove(&id);
            if self
                .spaces
                .remove(&id)
                .is_some_and(|held| !held.has_preserved_copy())
            {
                api.0.drop_kept(id).await;
            }
        }
        Ok(true)
    }

    async fn missing_keys<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
    ) -> Result<bool, Fault> {
        let mut missing = Vec::new();
        let mut accounts = std::collections::BTreeSet::new();
        let changed = self.groups.changed(self.caller(), &self.circle.trust);
        for held in self.owned() {
            let Some(target) = held.info.target else {
                continue;
            };
            for member in &held.info.members {
                let person = &member.person;
                if !member.joined
                    || member.inherited
                    || (self.has_direct(held.info.id, person.id)
                        && !changed.contains(&person.id.to_string()))
                {
                    continue;
                }
                missing.push((target, person.clone()));
                accounts.insert(person.id.to_string());
            }
        }
        let accounts: Vec<_> = accounts.into_iter().collect();
        self.people.extend(people(api, &accounts).await?);
        let mut operations = Vec::new();
        let mut granted = Vec::new();
        for (target, person) in missing {
            let account = person.id.to_string();
            let pair = (target.id, person.id);
            let code = match self.people.get(&account).and_then(Option::as_ref) {
                None => "KEY_MISSING",
                Some(key) => {
                    let familiarity = self.circle.trust.familiarity(&account, key)?;
                    match (self.access(), familiarity) {
                        (Access::EndToEnd, Familiarity::New) => "KEY_NEW",
                        (Access::EndToEnd, Familiarity::Changed) => "KEY_CHANGED",
                        _ if self.invited.contains(&pair) => {
                            operations.push(Operation::Add {
                                group: target.id.to_string(),
                                people: vec![account],
                            });
                            granted.push(pair);
                            continue;
                        }
                        _ => "MEMBER_NEW",
                    }
                }
            };
            let mut problem = Problem::person(code, target, &person);
            problem.title = title(store, target)?;
            self.waiting.push(problem);
        }
        if !self.change(api, &operations, Rows::default()).await? {
            return Ok(false);
        }
        for pair in granted {
            self.invited.remove(&pair);
        }
        Ok(true)
    }
}
