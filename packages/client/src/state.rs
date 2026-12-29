use std::collections::{HashMap, HashSet};

use milestones_contracts::sealed::PersonDto;
use milestones_core::Invitation;
use milestones_middleware::Person;
use rsauth::vault::{Access, Header, Memory, PublicKey};
use uuid::Uuid;

use crate::fault::Fault;
use crate::keys::{Circle, Ring, Seen};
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
    /// See [`Seen::settled`].
    pub settled: Option<String>,
    pub circle: Circle,
    /// Keys of other people that the server gave out since the start.
    pub keys: HashMap<Uuid, PublicKey>,
    pub spaces: HashMap<Uuid, Held>,
    /// Guest bindings awaiting a fresh read. These spaces cannot serve or receive records.
    pub deferred: HashMap<Uuid, Held>,
    /// Shared spaces whose records are on their way back to the account.
    pub ending: HashSet<Uuid>,
    /// Whom the person let into which space here. The server can say that others are in it too.
    pub invited: HashSet<(Uuid, Uuid)>,
    /// Who is in which space without having been let in, as far as this device knows.
    pub strangers: HashSet<(Uuid, Uuid)>,
    /// Who left which space and has to ask for a new seat, as the server said since the last
    /// synchronization.
    pub left: HashSet<(Uuid, Uuid)>,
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
            settled: None,
            circle,
            keys: HashMap::new(),
            spaces: HashMap::new(),
            deferred: HashMap::new(),
            ending: HashSet::new(),
            invited: HashSet::new(),
            strangers: HashSet::new(),
            left: HashSet::new(),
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

    pub fn seen(&self) -> Seen {
        Seen {
            memory: self.memory.clone(),
            restored_at: self.restored_at.clone(),
            sharing: Some(self.circle.seen(&self.ring)),
            sealed_groups: self.sealed_groups.clone(),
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
            self.unknown.clear();
            self.keys.clear();
        }
        Ok(())
    }
}
