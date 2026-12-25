use std::collections::{HashMap, HashSet};

use milestones_contracts::sealed::PersonDto;
use milestones_core::Invitation;
use milestones_middleware::Person;
use rsauth::vault::PublicKey;
use uuid::Uuid;

use crate::fault::Fault;
use crate::keys::{Circle, Ring, Seen, read_header};
use crate::problem::Problem;
use crate::server::{Api, Server};
use crate::sync::{Held, Opened, Resent};

/// What an unlocked device knows besides the records themselves.
pub(crate) struct State {
    pub account: Uuid,
    pub name: String,
    pub username: String,
    pub ring: Ring,
    pub epoch: i64,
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
    /// Work recovered from an interrupted project deletion during this unlock.
    pub recovered: usize,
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
    pub fn new(account: Uuid, ring: Ring, epoch: i64, circle: Circle) -> Self {
        Self {
            account,
            name: String::new(),
            username: String::new(),
            ring,
            epoch,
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
            recovered: 0,
            unknown: HashSet::new(),
            behind: true,
            stale: false,
            closed: Vec::new(),
            waiting: Vec::new(),
        }
    }

    pub fn seen(&self) -> Seen {
        Seen {
            epoch: self.epoch,
            sharing: Some(self.circle.seen(&self.ring)),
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

    /// Fails when another device replaced the key: this one has to be unlocked again.
    pub async fn require_current_key<S: Server>(&mut self, api: &Api<'_, S>) -> Result<(), Fault> {
        let header = read_header(api).await?;
        if header.kid != self.ring.current.kid().to_string() {
            return Err(Fault::rule(
                "Your key was replaced on another device. Unlock your data again.",
                "ENCRYPTION_LOCKED",
            ));
        }
        self.ring.current.verify(&header, Some(self.epoch))?;
        self.epoch = header.epoch;
        Ok(())
    }

    /// Reads the keys again that another device may have changed.
    pub async fn refresh_keys<S: Server>(&mut self, api: &Api<'_, S>) -> Result<(), Fault> {
        if self.stale {
            self.require_current_key(api).await?;
            let seen = self.circle.seen(&self.ring);
            self.circle = Circle::open(api, &self.ring, self.account, Some(&seen)).await?;
            self.unknown.clear();
            self.keys.clear();
        }
        Ok(())
    }
}
