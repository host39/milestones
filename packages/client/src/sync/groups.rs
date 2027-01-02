//! Read a single verified snapshot before asking how far the records of each space go.

use std::collections::{BTreeMap, HashMap};

use milestones_contracts::sealed::{PersonDto, SpaceDto, SpaceTargetDto};
use milestones_contracts::{RoleDto, SharedKindDto};
use rsauth::vault::{Access, Caller, HeldGroup, KeyRing, Keys, VaultError};
use uuid::Uuid;

use crate::fault::Fault;
use crate::problem::Problem;
use crate::random;
use crate::server::{Api, Server};
use crate::state::State;
use crate::vault::read_group_round;

fn seat(group: &HeldGroup, account: Uuid) -> bool {
    let name = account.to_string();
    group
        .members()
        .iter()
        .any(|member| member.account == name && member.accepted)
}

fn managed(group: &HeldGroup, owner: Uuid) -> bool {
    let name = owner.to_string();
    group.header().is_some_and(|header| {
        header
            .managers()
            .map(|member| member.account.as_str())
            .eq([name.as_str()])
    })
}

impl State {
    pub(crate) fn writing(&self, held: &super::Held) -> Option<&Keys> {
        if !held.has_target() {
            return Some(&self.ring.current);
        }
        let id = held.info.id.to_string();
        let trust = &self.circle.trust;
        if self.shut.contains_key(&held.info.id)
            || held.info.role == RoleDto::Viewer
            || held.info.owner.id == self.account
                && self.groups.due(self.caller(), trust, &id).unwrap_or(true)
        {
            return None;
        }
        self.groups.writing(&self.ring.current, trust, &id)
    }

    pub(crate) async fn read_groups<S: Server>(&mut self, api: &Api<'_, S>) -> Result<(), Fault> {
        self.people.clear();
        let access = self.access();
        let mut reset = false;
        loop {
            let caller = Caller {
                identity: &self.circle.identity,
                keys: &self.ring.current,
                access,
            };
            let revision = self.circle.vault_state().revision;
            let result = read_group_round(
                api,
                caller,
                revision,
                &mut self.groups,
                &mut self.circle.trust,
            )
            .await;
            match result {
                Err(Fault::Vault(VaultError::Restored)) if access == Access::Server && !reset => {
                    self.keep_earlier_group_ring();
                    self.restore_pull = true;
                    self.groups = KeyRing::new();
                    self.went_back = true;
                    reset = true;
                }
                Err(Fault::Vault(VaultError::OtherKey)) => {
                    self.require_current_key(api).await?;
                    return Err(VaultError::OtherKey.into());
                }
                result => {
                    self.shut = result?
                        .into_iter()
                        .filter_map(|(id, error)| Some((id.parse().ok()?, error)))
                        .collect();
                    return Ok(());
                }
            }
        }
    }

    pub(super) async fn finish_groups<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        before: &BTreeMap<String, String>,
    ) -> Result<(), Fault> {
        let mut seen = self.seen();
        self.update_snapshots(&mut seen.record_snapshots)?;
        let saved: Vec<_> = self
            .spaces
            .values()
            .filter(|held| {
                held.has_target()
                    && held.copy == super::Copy::Whole
                    && held.cache_position == Some(held.seq)
                    && seen
                        .record_snapshots
                        .get(&held.info.id)
                        .is_some_and(|saved| {
                            saved.history == held.info.history && saved.seq == held.seq
                        })
            })
            .map(|held| held.info.id.to_string())
            .collect();
        let mut groups = self.groups.clone();
        groups.after_records(before, &saved);
        seen.sealed_groups =
            Some(groups.seal(&mut random, &self.ring.current, &self.account.to_string())?);
        api.0.remember(&seen).await?;
        self.sealed_groups = seen.sealed_groups;
        self.record_snapshots = seen.record_snapshots;
        self.groups = groups;
        Ok(())
    }

    pub(crate) fn group_problem(
        &self,
        target: Option<SpaceTargetDto>,
        owner: &PersonDto,
        id: Uuid,
    ) -> Problem {
        let account = owner.id.to_string();
        if self.circle.trust.held(&account) {
            return Problem::closed(target, owner, &VaultError::KeyChanged(account));
        }
        match self.shut.get(&id) {
            Some(Fault::Vault(error)) => Problem::closed(target, owner, error),
            _ => Problem::closed(target, owner, &VaultError::Seal),
        }
    }

    pub(crate) fn verified_group(&self, id: Uuid, owner: Uuid) -> Option<&HeldGroup> {
        // A valid header chain can survive a manager's key rotation. Until
        // the person accepts the new contact, keep the old copy sealed.
        if self.shut.contains_key(&id) || self.circle.trust.held(&owner.to_string()) {
            return None;
        }
        let group = self.groups.group(&id.to_string())?;
        if group.header().is_none() {
            return (owner == self.account).then_some(group);
        }
        let top = group
            .parent()
            .and_then(|parent| self.groups.group(parent))
            .unwrap_or(group);
        managed(top, owner).then_some(group)
    }

    pub(super) fn verify_space(
        &self,
        info: &mut SpaceDto,
        goals: &HashMap<Uuid, SpaceDto>,
    ) -> bool {
        let owner = info.owner.id;
        let Some(group) = self.verified_group(info.id, owner) else {
            return false;
        };
        let Some(target) = &mut info.target else {
            return false;
        };
        if target.id != info.id {
            return false;
        }
        let owned = owner == self.account;
        // The child's accepted flag names its own seat. A pending direct
        // invitation does not cancel an already accepted grant through the goal.
        let direct = group.accepted() && seat(group, self.account);
        let mut inherited = false;
        if let Some(parent) = group.parent() {
            let Ok(goal_id) = parent.parse::<Uuid>() else {
                return false;
            };
            if target.kind != SharedKindDto::Project {
                return false;
            }
            if let Some(goal) = self.groups.group(parent).filter(|group| group.accepted()) {
                if goals
                    .get(&goal_id)
                    .is_none_or(|goal| goal.owner.id != owner)
                    || self.shut.contains_key(&goal_id)
                    || goal.parent().is_some()
                    || group
                        .header()
                        .and_then(|head| head.parent.as_ref())
                        .is_some_and(|slot| slot.kid != goal.keys().kid().to_string())
                {
                    return false;
                }
                inherited = goal.accepted() && seat(goal, self.account);
            } else if owned || !direct {
                return false;
            }
            target.goal_id = Some(goal_id);
        } else {
            target.goal_id = None;
        }
        if owned {
            return group.accepted()
                && self
                    .groups
                    .manages(&self.account.to_string(), &info.id.to_string());
        }
        // Every role must have its own accepted route. A direct viewer cannot
        // lend their seat to an expired inherited editor grant or vice versa.
        let mut joined = info
            .members
            .iter()
            .filter(|member| {
                member.person.id == self.account
                    && member.joined
                    && if member.inherited { inherited } else { direct }
            })
            .peekable();
        if joined.peek().is_none() {
            return false;
        }
        if !joined.any(|member| member.role == RoleDto::Editor) {
            info.role = RoleDto::Viewer;
        }
        true
    }
}
