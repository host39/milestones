//! Reading the changes of other devices, and sending those of this one.

use std::collections::{BTreeMap, HashMap, HashSet};

use milestones_contracts::sealed::{SealedRecordDto, SpaceDto, SpaceTargetDto, SpacesDto};
use milestones_contracts::{RoleDto, SharedKindDto};
use milestones_core::domains::sealed::RecordKind;
use milestones_core::{Member, Shared};
use milestones_device::Store;
use milestones_device::rows::{Inbox, Share};
use milestones_device::spaces::Space;
use milestones_planning::sharing::role;
use rsauth::vault::{Group, Keys, VaultError};
use uuid::Uuid;

use crate::fault::Fault;
use crate::problem::Problem;
use crate::server::{Api, Server};
use crate::share::target_dto;
use crate::state::State;

mod apply;
mod names;
mod read;
mod replacement;
mod restore;
mod send;

pub(crate) use read::open_record;
pub(crate) use send::Upload;

pub(crate) const SEALED: &str = "/api/v1/sealed";
pub(crate) const INVITATION: &str = "invitation";
const PAGE: usize = 1000;
/// Recovery attempts each file independently. Bound the work on one synchronization.
const FILES_PER_SYNC: usize = 16;

/// What the server has under one ID of a space.
#[derive(Debug)]
struct Kept {
    version: i64,
    /// The key it is sealed with. The proof of a removal has one too.
    kid: String,
    removed: bool,
    /// `false` when it does not open, or claims to be something that is not in this space. It is
    /// neither shown nor touched.
    usable: bool,
}

pub(crate) type RecordKey = (&'static str, Uuid);

pub(crate) struct Held {
    pub info: SpaceDto,
    /// `None` for the account's own space.
    pub group: Option<Group>,
    /// A removal or a temporary contact lookup failure still needs a group check.
    pub sharing_pending: bool,
    seq: i64,
    records: HashMap<RecordKey, Kept>,
    /// The key of the group that every later record has to have, because the group had it before
    /// everything until then was read.
    settled: Option<String>,
    /// Reads all of it again, because the server went back. Has what was found so far.
    again: Option<HashSet<RecordKey>>,
    copy: Copy,
    /// Names only, from this owner's earlier copy. Never load these rows into the active store.
    earlier_files: EarlierFiles,
}

#[derive(Default)]
struct EarlierFiles {
    names: Vec<(Uuid, String)>,
    // The position and history of the last row identify the retained copy.
    snapshot: Option<(i64, Option<Uuid>)>,
    after: i64,
    finished: bool,
}

/// The sealed records that are kept for the next start.
#[derive(Eq, PartialEq)]
enum Copy {
    Whole,
    /// Older than what the server has now. It stays until the server has all that is in it.
    Outdated,
    /// There are two histories. Keep the old sealed copy separate from the current view.
    Preserved,
    /// Has a gap or nothing, so nothing is added.
    Dropped,
}

/// A record that this device has and the server lost, with the version that the server has instead.
#[derive(Clone, Copy)]
pub(crate) struct Resent {
    space: Uuid,
    key: RecordKey,
    version: i64,
    /// The server no longer has the file bytes. Keep the metadata for the next unlock.
    missing: bool,
}

pub(crate) fn shared(target: SpaceTargetDto) -> Shared {
    match target.kind {
        SharedKindDto::Goal => Shared::Goal(target.id),
        SharedKindDto::Project => Shared::Project(target.id),
    }
}

impl Held {
    pub fn new(info: SpaceDto, group: Option<Group>) -> Self {
        Self {
            info,
            group,
            sharing_pending: false,
            seq: 0,
            records: HashMap::new(),
            settled: None,
            again: None,
            copy: Copy::Whole,
            earlier_files: EarlierFiles::default(),
        }
    }

    pub fn is_shared(&self) -> bool {
        self.info.target.is_some()
    }

    pub fn has_live_records(&self) -> bool {
        self.records.values().any(|kept| !kept.removed)
    }

    /// A shared space has one goal or project: its target.
    fn may_hold(&self, (kind, id): &RecordKey) -> bool {
        let target = self.info.target.map(shared);
        let expected = match *kind {
            "goal" => Shared::Goal(*id),
            "project" | "progress" => Shared::Project(*id),
            _ => return true,
        };
        target.is_none_or(|target| target == expected)
    }

    /// Whether somebody else has the key.
    fn is_open_to_others(&self) -> bool {
        let group = self.group.as_ref();
        group.is_some_and(|group| group.header().members.len() > 1)
    }

    /// Projects may move between goals, but a group never changes owner or target.
    fn continues_as(&self, next: &SpaceDto) -> bool {
        self.info.id == next.id
            && self.info.owner.id == next.owner.id
            && self.info.target.map(shared) == next.target.map(shared)
    }

    pub fn has_preserved_copy(&self) -> bool {
        self.copy == Copy::Preserved
    }

    /// Never publish a stale shared copy. Only a known private record can be
    /// restored automatically.
    fn unverified_removal(&mut self, key: RecordKey, record: &SealedRecordDto) -> Option<Resent> {
        let private = !self.is_shared();
        if self.copy == Copy::Whole {
            self.copy = Copy::Dropped;
        }
        if let Some(known) = self.records.get_mut(&key).filter(|kept| kept.usable) {
            known.version = record.version;
            if !known.removed {
                if private {
                    return Some(Resent {
                        space: self.info.id,
                        key,
                        version: record.version,
                        missing: false,
                    });
                }
                known.usable = false;
            }
            return None;
        }
        // Keep the version so that a later move back uses the correct successor.
        self.records.insert(
            key,
            Kept {
                version: record.version,
                kid: record.content.kid.clone(),
                removed: true,
                usable: false,
            },
        );
        None
    }

    fn start_again(&mut self) {
        self.seq = 0;
        self.settled = None;
        self.again = Some(HashSet::new());
        // A second restore can rewind the current view while the original fork
        // is still on disk. Acknowledging this replay must not erase that fork.
        if self.has_preserved_copy() {
            self.earlier_files = EarlierFiles::default();
        } else {
            self.copy = Copy::Outdated;
        }
    }

    fn space(&self, account: Uuid) -> Space {
        Space {
            id: self.info.id,
            owner: self.info.owner.id,
            account,
            role: role(self.info.role),
            target: self.info.target.map(shared),
            members: self
                .info
                .members
                .iter()
                .map(|member| Member {
                    account: member.person.id,
                    role: role(member.role),
                    invited_as: (!member.joined).then(|| member.person.name.clone()),
                    inherited: member.inherited,
                })
                .collect(),
        }
    }

    fn key(&self, state: &State, kid: &str) -> Result<Keys, VaultError> {
        match &self.group {
            None => state.ring.key(kid).cloned(),
            Some(group) => group.key(kid),
        }
    }

    fn current<'a>(&'a self, state: &'a State) -> &'a Keys {
        self.group.as_ref().map_or(&state.ring.current, Group::keys)
    }

    fn has_former_key(&self, state: &State, kid: &str) -> bool {
        let current = self.current(state).kid().to_string();
        kid != current && self.settled.as_ref() == Some(&current)
    }

    fn live(&self, key: &RecordKey) -> Option<&Kept> {
        self.records.get(key).filter(|kept| !kept.removed)
    }
}

/// A change from the server that the store does not have yet.
pub(crate) struct Opened {
    space: Uuid,
    owner: Uuid,
    key: RecordKey,
    content: Option<String>,
}
impl State {
    pub(crate) fn inbox_unreadable(&self) -> bool {
        self.spaces
            .get(&self.account)
            .and_then(|held| held.live(&(RecordKind::Inbox.as_str(), self.account)))
            .is_some_and(|kept| !kept.usable)
    }

    /// Reads everything that changed on the server. Nothing may be waiting for upload.
    pub async fn pull<S: Server>(&mut self, api: &Api<'_, S>, store: &Store) -> Result<(), Fault> {
        self.behind = true;
        self.ending.clear();
        self.closed.clear();
        let SpacesDto { mut spaces } = api.get(format!("{SEALED}/spaces")).await?;
        if api.0.hosted() {
            spaces.retain(|space| space.owner.id == self.account);
        }
        self.check_spaces(&spaces)?;
        if !api.0.hosted() {
            self.take_seats(api, &spaces).await?;
        }
        // The account's own records come first: nothing from elsewhere takes their place.
        spaces.sort_by_key(|space| space_order(self.account, space.owner.id, space.id));

        let private = spaces.len() == 1 && self.spaces.len() <= 1 && self.deferred.is_empty();
        let restored = spaces.iter().any(|info| {
            self.spaces
                .get(&info.id)
                .or_else(|| self.deferred.get(&info.id))
                .is_some_and(|held| held.info.history != info.history)
        });
        self.went_back |= restored;
        let current: HashSet<Uuid> = spaces.iter().map(|space| space.id).collect();
        let gone = |id: &Uuid| !current.contains(id);
        let gone: Vec<Uuid> = self
            .spaces
            .keys()
            .chain(self.deferred.keys())
            .copied()
            .filter(gone)
            .collect();
        for id in gone {
            if let Some(held) = self
                .spaces
                .remove(&id)
                .or_else(|| self.deferred.remove(&id))
            {
                // A restored installation can be older than an invitation this device accepted.
                // Keep its sealed copy separate even though the workspace can no longer open it.
                let keep = restored || held.has_preserved_copy();
                self.forget(held);
                if !keep {
                    api.0.drop_kept(id).await;
                }
            }
        }
        let mut file_budget = FILES_PER_SYNC;
        for info in spaces {
            let id = info.id;
            let owned = info.owner.id == self.account;
            if let Some(previous) = self.deferred.remove(&id) {
                self.spaces.insert(id, previous);
            }
            if let Err(fault) = self.read_space(api, info, private, &mut file_budget).await {
                if owned {
                    return Err(fault);
                }
                if fault.is_temporary_read()
                    && let Some(mut held) = self.spaces.remove(&id)
                {
                    // Retry from the sealed cache. Keep the known binding and key boundary
                    // outside the active spaces, even if a later page failed mid-read.
                    self.closed.push(Problem::unavailable(&held.info));
                    let mut previous = Held::new(held.info.clone(), None);
                    previous.settled = held.settled.take();
                    self.deferred.insert(id, previous);
                    self.forget(held);
                    continue;
                }
                if !fault.is_missing() {
                    return Err(fault);
                }
                // A membership can disappear after listing, or the owner can
                // finish removing the group seat before the membership itself.
                // Discard just this guest copy, including any partially read page.
                if let Some(held) = self.spaces.remove(&id) {
                    self.forget(held);
                }
                api.0.drop_kept(id).await;
            }
        }
        self.check_targets(store);
        self.show_spaces(store);
        self.apply(store);
        self.name_authors(api, store).await?;
        if !api.0.hosted() {
            self.circle.save(api, &self.ring).await?;
        }
        self.stale = false;
        self.behind = false;
        Ok(())
    }

    /// The account's own space is the only one without a target, and nobody else owns it.
    fn check_spaces(&mut self, spaces: &[SpaceDto]) -> Result<(), Fault> {
        let mixed_up = || {
            Fault::rule(
                "The server mixed up what is yours and what is shared. Nothing was sent.",
                "ENCRYPTION_MIXED_UP",
            )
        };
        let mut ids = HashSet::new();
        let mut owned = HashSet::new();
        for space in spaces {
            let is_own = space.owner.id == self.account;
            let is_private = space.id == self.account;
            // Keep our original work and metadata intact when the answer changes.
            if let Some(held) = self
                .spaces
                .get(&space.id)
                .or_else(|| self.deferred.get(&space.id))
                && (is_own || held.info.owner.id == self.account)
                && !held.continues_as(space)
            {
                self.closed.push(Problem::closed(
                    held.info.target,
                    &held.info.owner,
                    &VaultError::Seal,
                ));
                return Err(mixed_up());
            }
            if is_private != space.target.is_none()
                || space.history.is_nil()
                || !(0..=space.seq).contains(&space.restore_seq)
                || is_own != (space.role == RoleDto::Owner)
                || (is_private && !is_own)
                || !ids.insert(space.id)
                || (is_own && !owned.insert(space.target.map(shared)))
            {
                return Err(mixed_up());
            }
        }
        if !ids.contains(&self.account) {
            return Err(mixed_up());
        }
        Ok(())
    }

    /// What this account made each of its groups for, as its own space says now.
    fn shares(&self, store: &Store) -> BTreeMap<Uuid, Share> {
        let key = (RecordKind::Inbox.as_str(), self.account);
        let read = self.unapplied.iter().rfind(|item| item.key == key);
        read.and_then(|item| serde_json::from_str::<Inbox>(item.content.as_deref()?).ok())
            .map_or_else(|| store.shares(self.account), |inbox| inbox.shares)
    }

    /// The server says which goal or project a space is for, and everything in that one is sealed
    /// for the people of the space. For its own spaces the account wrote down whether it is true.
    /// For those of others, the records say it.
    fn check_targets(&mut self, store: &Store) {
        let shares = self.shares(store);
        // Without the decisions nothing is sealed for anybody else.
        let decided = !self.inbox_unreadable();
        let mut closed = Vec::new();
        for (id, held) in &self.spaces {
            let Some(target) = held.info.target else {
                continue;
            };
            let kind = match target.kind {
                SharedKindDto::Goal => RecordKind::Goal,
                SharedKindDto::Project => RecordKind::Project,
            };
            let key = (kind.as_str(), target.id);
            let is_own = held.info.owner.id == self.account;
            // For a space of somebody else, every other space counts: what the account writes for
            // the people of one must not reach those of another.
            let is_elsewhere = self.spaces.iter().any(|(other, held)| {
                other != id
                    && (!is_own || held.info.owner.id == self.account)
                    && held.live(&key).is_some_and(|kept| kept.usable)
            });
            let share = shares.get(id);
            if !is_own {
                // A new group can be empty, and a moved target leaves a removal.
                // Do not remember a proposed binding based on unrelated rows alone.
                if share.is_some()
                    || is_elsewhere
                    || (!held.records.contains_key(&key) && held.has_live_records())
                {
                    closed.push(*id);
                }
                continue;
            }
            let is_target = share.is_some_and(|share| share.target == shared(target));
            let ended = share.is_some_and(|share| share.ended);
            let found = held.live(&key);
            if (decided && (!is_target || (ended && held.has_live_records())))
                || found.is_some_and(|kept| !kept.usable)
            {
                closed.push(*id);
            } else if ended || (held.is_open_to_others() && (found.is_none() || is_elsewhere)) {
                // Its end was interrupted.
                self.ending.insert(*id);
            }
        }
        for id in closed {
            if let Some(held) = self.spaces.remove(&id) {
                let SpaceDto { target, owner, .. } = &held.info;
                // Name what the person shared, whatever the server says.
                let made_for = shares.get(&id).map(|share| target_dto(share.target, None));
                self.closed.push(Problem::closed(
                    made_for.or(*target),
                    owner,
                    &VaultError::Seal,
                ));
                self.forget(held);
            }
        }
    }

    /// The records of a space that is gone, or that starts over.
    fn forget(&mut self, held: Held) {
        let space = held.info.id;
        let owner = held.info.owner.id;
        let removed = held.records.into_keys().map(|key| Opened {
            space,
            owner,
            key,
            content: None,
        });
        self.unapplied.extend(removed);
    }

    /// A record that opened in the signed-in account's own private space.
    pub(crate) fn has_usable_private_record(&self, kind: RecordKind, id: Uuid) -> bool {
        self.spaces.get(&self.account).is_some_and(|held| {
            held.info.id == self.account
                && held.info.owner.id == self.account
                && !held.is_shared()
                && held.info.role == RoleDto::Owner
                && held
                    .live(&(kind.as_str(), id))
                    .is_some_and(|kept| kept.usable)
        })
    }

    /// How many records of a space cannot be shown.
    pub fn unreadable(&self) -> impl Iterator<Item = (&SpaceDto, usize)> {
        self.spaces.values().filter_map(|held| {
            let count = held.records.values().filter(|kept| !kept.usable).count();
            (count > 0).then_some((&held.info, count))
        })
    }

    /// Live records of the account's own space that cannot be read.
    pub fn has_unreadable(&self) -> bool {
        self.unreadable().any(|(space, _)| space.id == self.account)
    }

    /// Only the owner's records go into a backup. A record replicated across spaces
    /// is missing only when none of its copies opened.
    pub fn backup_omissions(&self) -> impl Iterator<Item = (RecordKind, Uuid)> {
        let own = self
            .spaces
            .values()
            .filter(|held| held.info.owner.id == self.account);
        let mut missing = std::collections::BTreeSet::new();
        for held in own.clone() {
            for (&key, kept) in &held.records {
                if !kept.removed && !kept.usable {
                    missing.insert(key);
                }
            }
        }
        for problem in &self.closed {
            if problem.account == Some(self.account)
                && let Some(target) = problem.target
            {
                let kind = match target.kind {
                    SharedKindDto::Goal => RecordKind::Goal,
                    SharedKindDto::Project => RecordKind::Project,
                };
                missing.insert((kind.as_str(), target.id));
            }
        }
        if !missing.is_empty() {
            for held in own {
                for (key, kept) in &held.records {
                    if !kept.removed && kept.usable {
                        missing.remove(key);
                    }
                }
            }
        }
        missing
            .into_iter()
            .filter_map(|(kind, id)| Some((kind.parse().ok()?, id)))
    }

    pub fn position(&self) -> i64 {
        self.spaces.get(&self.account).map_or(0, |held| held.seq)
    }

    /// Keep a pending operation tied to the history the device actually saw.
    pub fn observed_path(&self, path: &str) -> Result<String, Fault> {
        Ok(format!("{path}?accountHistory={}", self.account_history()?))
    }

    pub fn account_history(&self) -> Result<Uuid, Fault> {
        self.spaces
            .get(&self.account)
            .map(|held| held.info.history)
            .ok_or_else(|| Fault::Answer("missing private space".to_owned()))
    }
}

fn space_order(account: Uuid, owner: Uuid, space: Uuid) -> (bool, bool, Uuid, Uuid) {
    (owner != account, space != account, owner, space)
}

/// The title of a goal or a project header, wherever the row keeps it.
pub(crate) fn read_title(content: &[u8]) -> Option<String> {
    let content: serde_json::Value = serde_json::from_slice(content).ok()?;
    let row = content.get("header").unwrap_or(&content);
    let title = row.get("title").or_else(|| row.get("fields")?.get("title"));
    title?.as_str().map(str::to_owned)
}

#[cfg(test)]
mod tests;
