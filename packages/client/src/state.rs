use std::collections::{HashMap, HashSet};

use milestones_contracts::sealed::PersonDto;
use milestones_core::Invitation;
use milestones_middleware::Person;
use rsauth::vault::{Access, Caller, Header, KeyRing, Memory, People};
use uuid::Uuid;

use crate::fault::Fault;
use crate::keys::{Circle, Ring, Seen, SpaceSnapshot};
use crate::problem::Problem;
use crate::server::{Api, Server};
use crate::sync::{Held, Opened, Resent};
use crate::vault;

/// What an unlocked device knows besides the records themselves.
pub(crate) struct State {
    pub account: Uuid,
    pub name: String,
    pub username: String,
    pub ring: Ring,
    pub memory: Memory,
    pub restored_at: Option<String>,
    pub(crate) sealed_groups: Option<String>,
    pub(crate) seen_account_history: Option<Uuid>,
    pub(crate) record_snapshots: HashMap<Uuid, SpaceSnapshot>,
    pub(crate) earlier_group_rings: Vec<String>,
    pub(crate) lost_copies: HashSet<Uuid>,
    pub(crate) restore_pull: bool,
    pub(crate) check_gone: HashSet<Uuid>,
    /// See [`Seen::settled`].
    pub settled: Option<String>,
    /// Rejected maintenance needs a repaired record. An ordinary edit can trigger
    /// another pull before the next maintenance attempt.
    pub reseal_blocked: bool,
    pub circle: Circle,
    pub groups: KeyRing,
    pub shut: HashMap<Uuid, Fault>,
    pub people: People,
    pub spaces: HashMap<Uuid, Held>,
    pub unplaced: bool,
    /// Retain the identity of temporarily unavailable guest spaces until a
    /// subsequent list either permits a retry or retires the sealed copy.
    pub deferred: HashMap<Uuid, Held>,
    /// Shared spaces whose records are on their way back to the account.
    /// Whom the person let into which space here. The server can say that others are in it too.
    pub invited: HashSet<(Uuid, Uuid)>,
    pub invitations: Vec<Invitation>,
    pub invitation_problems: Vec<Problem>,
    /// Authors who left what they wrote in, and `None` for those who are gone.
    pub authors: HashMap<Uuid, Option<Person>>,
    pub inviters: HashMap<Uuid, PersonDto>,
    pub unapplied: Vec<Opened>,
    /// What the server lost and this device still has.
    pub resent: Vec<Resent>,
    /// The server served something older than what it had before.
    pub went_back: bool,
    /// Keys that were looked for and not found.
    pub unknown: HashSet<(Uuid, String)>,
    /// The server may have something that the store lacks: pull before the next change.
    pub behind: bool,
    /// Another device changed keys: read the groups and the trust again.
    pub stale: bool,
    pub closed: Vec<Problem>,
    pub waiting: Vec<Problem>,
}

impl State {
    pub fn new(account: Uuid, ring: Ring, memory: Memory, circle: Circle) -> Self {
        Self {
            account,
            name: String::new(),
            username: String::new(),
            ring,
            memory,
            restored_at: None,
            sealed_groups: None,
            seen_account_history: None,
            record_snapshots: HashMap::new(),
            earlier_group_rings: Vec::new(),
            lost_copies: HashSet::new(),
            restore_pull: false,
            check_gone: HashSet::new(),
            settled: None,
            reseal_blocked: false,
            circle,
            groups: KeyRing::new(),
            shut: HashMap::new(),
            people: People::new(),
            spaces: HashMap::new(),
            unplaced: true,
            deferred: HashMap::new(),
            invited: HashSet::new(),
            invitations: Vec::new(),
            invitation_problems: Vec::new(),
            authors: HashMap::new(),
            inviters: HashMap::new(),
            unapplied: Vec::new(),
            resent: Vec::new(),
            went_back: false,
            unknown: HashSet::new(),
            behind: true,
            stale: false,
            closed: Vec::new(),
            waiting: Vec::new(),
        }
    }

    pub fn caller(&self) -> Caller<'_> {
        Caller {
            identity: &self.circle.identity,
            keys: &self.ring.current,
            access: self.access(),
        }
    }

    pub fn seen(&self) -> Seen {
        Seen {
            memory: self.memory.clone(),
            restored_at: self.restored_at.clone(),
            sharing: Some(self.circle.seen(&self.ring)),
            sealed_groups: self.sealed_groups.clone(),
            account_history: self.seen_account_history,
            record_snapshots: self.record_snapshots.clone(),
            earlier_group_rings: self.earlier_group_rings.clone(),
            lost_copies: self.lost_copies.clone(),
            settled: self.settled.clone(),
        }
    }

    /// Remembers that the server may have more or other records than this device thinks.
    pub fn distrust(&mut self, fault: &Fault) {
        self.behind = true;
        self.stale |= fault.is_behind()
            || fault.code() == milestones_core::domains::sealed::SEALED_HISTORY_CHANGED;
        self.distrust_sent();
    }

    pub fn access(&self) -> Access {
        self.memory.access().unwrap_or(Access::Server)
    }

    /// Fails before any write when the device no longer holds the current key.
    pub async fn require_current_key<S: Server>(
        &mut self,
        api: &Api<'_, S>,
    ) -> Result<Header, Fault> {
        let (header, retired) = vault::read(api).await?;
        let memory = vault::ready(&self.ring.current, &self.memory, header.as_ref(), &retired)?;
        self.remember(api, memory).await?;
        header.ok_or_else(vault::locked)
    }

    pub async fn remember<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        memory: Memory,
    ) -> Result<(), Fault> {
        if self.memory == memory {
            return Ok(());
        }
        let mut seen = self.seen();
        seen.memory = memory;
        api.0.remember(&seen).await?;
        self.memory = seen.memory;
        Ok(())
    }

    /// Reads the keys again that another device may have changed.
    pub async fn refresh_keys<S: Server>(&mut self, api: &Api<'_, S>) -> Result<(), Fault> {
        if self.stale {
            self.require_current_key(api).await?;
            let seen = self.circle.seen(&self.ring);
            self.circle =
                Circle::open(api, &self.ring, self.account, Some(&seen), self.access()).await?;
            self.people.clear();
        }
        Ok(())
    }
}
