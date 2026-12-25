//! Makes, moves and ends the spaces of what the account shares.

use std::collections::{HashMap, HashSet};

use milestones_contracts::sealed::{
    PersonDto, SaveSpaceRequest, SavedSpaceDto, SpaceDto, SpaceTargetDto,
};
use milestones_contracts::{DetailsResponse, RoleDto};
use milestones_core::Shared;
use milestones_device::Store;
use milestones_device::rows::DirectGrant;
use rsauth::vault::{Caller, Group, VaultError};
use uuid::Uuid;

use crate::fault::Fault;
use crate::keys::GROUPS;
use crate::problem::Problem;
use crate::random;
use crate::server::{Api, Server};
use crate::share::{excluded, target_dto, title};
use crate::state::State;
use crate::sync::{Held, SEALED, Upload, shared};

struct Plan {
    missing: Vec<(Shared, Option<Uuid>)>,
    moved: Vec<(Uuid, SpaceTargetDto)>,
    ended: Vec<Uuid>,
}

impl State {
    /// Whether the owner let an account into a space. Only devices of the owner sign who has the
    /// key, so the group knows, and the server could name anybody.
    pub(super) fn is_let_in(&self, store: &Store, held: &Held, account: Uuid) -> bool {
        if excluded(store, self.account, held.info.id, account) {
            return false;
        }
        let group = held.group.as_ref();
        group.is_some_and(|group| group.header().member(&account.to_string()).is_some())
            || self.invited.contains(&(held.info.id, account))
    }

    /// Whether the server names people whom this device did not see being let in, for the first
    /// time since the last synchronization.
    fn meets_strangers(&mut self, store: &Store) -> bool {
        let strangers: Vec<(Uuid, Uuid)> = self
            .owned()
            .flat_map(|held| {
                let direct = held.info.members.iter().filter(|member| !member.inherited);
                direct
                    .map(|member| member.person.id)
                    .filter(|account| {
                        !self.is_let_in(store, held, *account)
                            && store.direct_grant(self.account, held.info.id, *account)
                                != Some(DirectGrant::Removed)
                    })
                    .map(|account| (held.info.id, account))
            })
            .collect();
        let known = self.strangers.len();
        self.strangers.extend(strangers);
        self.strangers.len() > known
    }

    /// Before resending or moving any work, apply decisions from every owner device,
    /// even when the server still lists an old membership.
    pub(crate) async fn finish_removals<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
    ) -> Result<(), Fault> {
        if self.require_grants().is_err() {
            return Ok(());
        }
        let owner = self.account;
        self.invited
            .retain(|(space, person)| !excluded(store, owner, *space, *person));
        let pending: Vec<_> = self
            .owned()
            .filter(|held| !self.ending.contains(&held.info.id))
            .filter_map(|held| {
                let id = held.info.id;
                held.group
                    .as_ref()?
                    .header()
                    .members
                    .iter()
                    .any(|member| {
                        member
                            .account
                            .parse()
                            .is_ok_and(|person| excluded(store, owner, id, person))
                    })
                    .then_some(id)
            })
            .collect();
        if !pending.is_empty() {
            self.note_unfinished();
            for id in pending {
                self.seat_apart(api, store, id, true).await?;
            }
            self.circle.save(api, &self.ring).await?;
        }
        Ok(())
    }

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
        match self.push(api, store, upload).await {
            Err(fault) if fault.is_refusal() => {
                tracing::warn!(code = fault.code(), "client.upkeep.refused");
                store.revert();
                self.note_unfinished();
                Ok(false)
            }
            result => result.map(|()| true),
        }
    }

    /// One group that cannot change must not stop the others.
    async fn seat_apart<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
        id: Uuid,
        removals_only: bool,
    ) -> Result<(), Fault> {
        match self.seat(api, store, id, removals_only).await {
            Err(fault) if fault.is_refusal() || matches!(fault, Fault::Vault(_)) => {
                tracing::warn!(space_id = %id, code = fault.code(), "client.space.unfinished");
                self.note_unfinished();
                Ok(())
            }
            result => result,
        }
    }

    /// Does what the owner of shared things has to do after any change: every shared goal and
    /// project has a key of its own, and exactly the people in it can open it. It can stop
    /// anywhere, and the next run continues.
    ///
    /// Answers whether the server has to be read again.
    pub async fn settle<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
    ) -> Result<bool, Fault> {
        if self.owned().next().is_none() {
            self.waiting.clear();
            return Ok(false);
        }
        if self.require_grants().is_err() {
            self.note_unfinished();
            return Ok(false);
        }
        let Plan {
            missing,
            moved,
            ended,
        } = self.plan(store);
        let mut changed = !(missing.is_empty() && moved.is_empty());
        for (id, target) in moved {
            let request = SaveSpaceRequest {
                account_history: self.account_history()?,
                target,
            };
            api.send("PUT", format!("{SEALED}/spaces/{id}"), &request)
                .await?;
        }
        for (target, goal) in missing {
            self.create_space(api, store, target, goal).await?;
        }
        self.ending.extend(ended.iter().copied());
        if changed || !ended.is_empty() {
            self.show_spaces(store);
        }
        // Nobody else gets a key before everything is where it belongs.
        let placed = self.push_apart(api, store, Upload::Action).await?;
        if placed {
            changed |= self.end_spaces(api, store, ended).await?;
        } else {
            // Everything stays where it is, so that the person can change it there.
            for id in ended {
                self.ending.remove(&id);
            }
            self.show_spaces(store);
        }
        if changed && placed {
            self.circle.save(api, &self.ring).await?;
            return Ok(true);
        }

        self.waiting.clear();
        if !placed {
            self.note_unfinished();
        }
        let owned: Vec<Uuid> = self.owned().map(|held| held.info.id).collect();
        if self.meets_strangers(store) {
            // Another device of the owner may have let them in.
            self.stale = true;
            return Ok(true);
        }
        for id in owned {
            self.seat_apart(api, store, id, !placed).await?;
        }
        self.circle.save(api, &self.ring).await?;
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

    /// Which spaces to make, move to another goal, and end.
    fn plan(&self, store: &Store) -> Plan {
        let live: HashMap<Shared, Option<Uuid>> = store.owned(self.account).into_iter().collect();
        let invites = |held: &Held| held.info.members.iter().any(|member| !member.inherited);
        let goals: HashSet<Uuid> = self
            .owned()
            .filter(|held| invites(held) && !self.ending.contains(&held.info.id))
            .filter_map(|held| match held.info.target.map(shared)? {
                Shared::Goal(id) => live.contains_key(&Shared::Goal(id)).then_some(id),
                Shared::Project(_) => None,
            })
            .collect();
        let shared_goal = |goal: Option<Uuid>| goal.filter(|goal| goals.contains(goal));

        let mut missing: Vec<(Shared, Option<Uuid>)> = live
            .iter()
            .filter(|(target, goal)| {
                matches!(target, Shared::Project(_))
                    && shared_goal(**goal).is_some()
                    && self.space_of(self.account, **target).is_none()
            })
            .map(|(target, goal)| (*target, *goal))
            .collect();
        missing.sort_by_key(|(target, _)| target.id());

        let mut ended = Vec::new();
        let mut moved = Vec::new();
        for held in self.owned() {
            let Some(space) = held.info.target else {
                continue;
            };
            let target = shared(space);
            if self.ending.contains(&held.info.id) {
                ended.push(held.info.id);
                continue;
            }
            let Some(goal) = live.get(&target) else {
                ended.push(held.info.id);
                continue;
            };
            let goal = shared_goal(*goal);
            if !invites(held) && goal.is_none() {
                ended.push(held.info.id);
            } else if space.goal_id != goal {
                moved.push((held.info.id, target_dto(target, goal)));
            }
        }
        Plan {
            missing,
            moved,
            ended,
        }
    }

    /// Ends the spaces that nothing is left in. Answers whether one ended.
    async fn end_spaces<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
        ended: Vec<Uuid>,
    ) -> Result<bool, Fault> {
        let mut changed = false;
        for id in ended {
            // A move leaves unreadable records untouched. Keep their warning and the
            // owner's keys, without retrying a deletion the server cannot accept.
            if self.spaces.get(&id).is_some_and(Held::has_live_records) {
                continue;
            }
            // First, so that a server that keeps the space cannot use it again.
            if store
                .shares(self.account)
                .get(&id)
                .is_some_and(|share| !share.ended)
            {
                self.save_decision(api, store, |store, owner| store.end_share(owner, id))
                    .await?;
            }
            let path = self.observed_path(&format!("{SEALED}/spaces/{id}"))?;
            match api.act("DELETE", path).await {
                // It is gone, and the server still names it.
                Err(fault) if fault.is_missing() => {
                    if let Some(info) = self.spaces.get(&id).map(|held| &held.info) {
                        let problem = Problem::closed(info.target, &info.owner, &VaultError::Seal);
                        self.closed.push(problem);
                    }
                    continue;
                }
                result => result?,
            };
            changed = true;
            let held = self.spaces.remove(&id);
            self.ending.remove(&id);
            self.circle.trust.forget(&id.to_string());
            // These are spaces we own. Ending a share moves its current records,
            // but cannot acknowledge an earlier history on this device.
            if !held.is_some_and(|held| held.has_preserved_copy()) {
                api.0.drop_kept(id).await;
            }
        }
        Ok(changed)
    }

    /// Makes the key of a goal or project. Its records move with the next push.
    pub(super) async fn create_space<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
        target: Shared,
        goal: Option<Uuid>,
    ) -> Result<Uuid, Fault> {
        let id = milestones_core::clock::identifier();
        // Every device of the owner knows what the group is for before the server does.
        self.save_decision(api, store, |store, owner| {
            store.begin_share(owner, id, target)
        })
        .await?;
        let me = self.own_seat();
        let mut trust = self.circle.trust.clone();
        let (group, change) = Group::create(
            &mut random,
            Caller {
                identity: &self.circle.identity,
                keys: &self.ring.current,
                access: self.access(),
            },
            &mut trust,
            &id.to_string(),
            &[me],
        )?;
        api.send("POST", GROUPS, &change).await?;
        let target = target_dto(target, goal);
        let request = SaveSpaceRequest {
            account_history: self.account_history()?,
            target,
        };
        let reply = api
            .send("PUT", format!("{SEALED}/spaces/{id}"), &request)
            .await?;
        let DetailsResponse {
            data: SavedSpaceDto { history },
        } = serde_json::from_slice(&reply.body)?;
        if history.is_nil() {
            return Err(Fault::Answer("missing shared space history".to_owned()));
        }
        self.circle.trust = trust;
        let info = SpaceDto {
            id,
            owner: PersonDto {
                id: self.account,
                name: self.name.clone(),
                username: Some(self.username.clone()),
            },
            target: Some(target),
            role: RoleDto::Owner,
            history,
            previous_history: None,
            restore_seq: 0,
            seq: 0,
            members: Vec::new(),
        };
        self.spaces.insert(id, Held::new(info, Some(group)));
        Ok(id)
    }
}
