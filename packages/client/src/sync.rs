//! Reading the changes of other devices, and sending those of this one.

use std::collections::{HashMap, HashSet};

use milestones_contracts::sealed::{SealedRecordDto, SpaceDto, SpaceTargetDto, SpacesDto};
use milestones_contracts::{RoleDto, SharedKindDto};
use milestones_core::domains::sealed::RecordKind;
use milestones_core::{Member, Shared};
use milestones_device::Store;
use milestones_device::spaces::Space;
use milestones_planning::sharing::role;
use rsauth::vault::{Keys, VaultError};
use uuid::Uuid;

use crate::fault::Fault;
use crate::problem::Problem;
use crate::server::{Api, Server};
use crate::state::State;

mod apply;
mod groups;
mod names;
mod read;
mod replacement;
mod restore;
mod send;
mod snapshot;

pub(crate) use snapshot::EarlierRings;

pub(crate) use read::open_record;
pub(crate) use send::Upload;

pub(crate) const SEALED: &str = "/api/v1/sealed";
pub(crate) const INVITATION: &str = "invitation";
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
    witness: Option<Box<snapshot::Witness>>,
}

pub(crate) type RecordKey = (&'static str, Uuid);

pub(crate) struct Held {
    pub info: SpaceDto,
    cache_position: Option<i64>,
    rebuild_cache: bool,
    seq: i64,
    records: HashMap<RecordKey, Kept>,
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
    private_repair: bool,
}

pub(crate) fn shared(target: SpaceTargetDto) -> Shared {
    match target.kind {
        SharedKindDto::Goal => Shared::Goal(target.id),
        SharedKindDto::Project => Shared::Project(target.id),
    }
}

impl Held {
    pub fn new(info: SpaceDto) -> Self {
        Self {
            info,
            cache_position: None,
            rebuild_cache: false,
            seq: 0,
            records: HashMap::new(),
            again: None,
            copy: Copy::Whole,
            earlier_files: EarlierFiles::default(),
        }
    }

    pub fn has_target(&self) -> bool {
        self.info.target.is_some()
    }

    pub(crate) fn has_record(&self, kind: RecordKind, id: Uuid) -> bool {
        self.records.contains_key(&(kind.as_str(), id))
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
    fn unverified_removal(
        &mut self,
        key: RecordKey,
        record: &SealedRecordDto,
        private: bool,
    ) -> Option<Resent> {
        let repair = private && !self.has_preserved_copy();
        if self.copy == Copy::Whole {
            self.copy = Copy::Dropped;
        }
        if let Some(known) = self.records.get_mut(&key).filter(|kept| kept.usable) {
            known.version = record.version;
            if !known.removed {
                if repair {
                    return Some(Resent {
                        space: self.info.id,
                        key,
                        version: record.version,
                        missing: false,
                        private_repair: true,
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
                witness: None,
            },
        );
        None
    }

    fn start_again(&mut self) {
        self.seq = 0;
        self.cache_position = None;
        self.rebuild_cache = false;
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
        if self.has_target() {
            state
                .groups
                .group(&self.info.id.to_string())
                .ok_or(VaultError::OtherKey)?
                .key(kid)
        } else {
            state.ring.key(kid).cloned()
        }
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
        self.restore_pull = false;
        self.check_gone.clear();
        let mut retry = None;
        let before = loop {
            self.closed.clear();
            self.read_groups(api).await?;
            // Reconciling the listing can reveal a key newer than its record positions.
            let before = self.groups.before_records();
            let (spaces, private) = self.spaces_to_read(api, retry.is_some()).await?;
            // A guest can see a record made just after a key rotation. Recheck the
            // signed placement, membership and positions before opening it.
            // Record-page repair can hold more than one decoder across awaits.
            retry = Box::pin(self.read_spaces(api, spaces, private, retry)).await?;
            if retry.is_none() {
                break before;
            }
        };
        self.check_targets();
        self.show_spaces(store);
        self.apply(store);
        self.forget_observed_deletions(api, store).await;
        self.went_back |= !self.lost_copies.is_empty();
        self.seen_account_history = self.spaces.get(&self.account).map(|held| held.info.history);
        self.name_authors(api, store).await?;
        if !api.0.hosted() {
            self.circle.save(api, &self.ring).await?;
            self.finish_groups(api, &before).await?;
        }
        self.stale = false;
        self.behind = false;
        Ok(())
    }

    async fn spaces_to_read<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        retry: bool,
    ) -> Result<(Vec<SpaceDto>, bool), Fault> {
        let mut spaces = self.listed_spaces(api, retry).await?;
        let goals: HashMap<_, _> = spaces
            .iter()
            .filter(|info| {
                info.target.is_some_and(|target| {
                    target.kind == SharedKindDto::Goal && target.id == info.id
                })
            })
            .map(|info| (info.id, info.clone()))
            .collect();
        spaces.retain_mut(|info| {
            if info.id == self.account || self.verify_space(info, &goals) {
                return true;
            }
            self.closed
                .push(self.group_problem(info.target, &info.owner, info.id));
            false
        });
        // The account's own records come first: nothing from elsewhere takes their place.
        spaces.sort_by_key(|space| space_order(self.account, space.owner.id, space.id));

        let private = spaces.len() == 1 && self.spaces.len() <= 1 && self.deferred.is_empty();
        let account_changed = spaces.iter().any(|info| {
            info.id == self.account
                && self
                    .seen_account_history
                    .is_some_and(|history| history != info.history)
        });
        let restored = account_changed
            || spaces.iter().any(|info| {
                self.spaces
                    .get(&info.id)
                    .or_else(|| self.deferred.get(&info.id))
                    .is_some_and(|held| held.info.history != info.history)
                    || self
                        .record_snapshots
                        .get(&info.id)
                        .is_some_and(|saved| saved.history != info.history)
            });
        self.restore_pull |= restored;
        self.went_back |= restored;
        let current: HashSet<Uuid> = spaces.iter().map(|space| space.id).collect();
        if !api.0.hosted() {
            if account_changed {
                self.keep_earlier_group_ring();
            }
            self.preserve_missing(&current);
        }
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
                let keep = self.restore_pull
                    || self.lost_copies.contains(&id)
                    || held.has_preserved_copy()
                    || self
                        .closed
                        .iter()
                        .any(|problem| problem.target.is_some_and(|target| target.id == id));
                self.forget(held);
                if !keep {
                    api.0.drop_kept(id).await;
                }
            }
        }
        Ok((spaces, self.may_rewind_private_copy(private)))
    }

    /// Reconcile invitations and a group created between the group and space reads.
    async fn listed_spaces<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        retry: bool,
    ) -> Result<Vec<SpaceDto>, Fault> {
        let SpacesDto { mut spaces } = api.get(format!("{SEALED}/spaces")).await?;
        if api.0.hosted() {
            spaces.retain(|space| space.owner.id == self.account);
        }
        self.check_spaces(&spaces)?;
        if !retry
            && spaces.iter().any(|info| {
                info.id != self.account
                    && !self.shut.contains_key(&info.id)
                    && self.groups.group(&info.id.to_string()).is_none()
            })
        {
            self.read_groups(api).await?;
        }
        if !api.0.hosted() {
            let mut joined = false;
            for info in &spaces {
                if info.owner.id != self.account
                    && info.members.iter().any(|member| {
                        member.person.id == self.account && !member.inherited && member.joined
                    })
                    && self
                        .verified_group(info.id, info.owner.id)
                        .is_some_and(|group| !group.accepted())
                {
                    let own = spaces
                        .iter()
                        .find(|space| space.id == self.account)
                        .ok_or(VaultError::Seal)?;
                    let path = format!(
                        "{SEALED}/spaces/{}/invitation?accountHistory={}",
                        info.id, own.history
                    );
                    api.act("POST", path).await?;
                    joined = true;
                }
            }
            if joined {
                self.read_groups(api).await?;
            }
        }
        Ok(spaces)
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
                || space.target.is_some_and(|target| target.id != space.id)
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

    fn check_targets(&mut self) {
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
            if held.live(&key).is_some_and(|kept| !kept.usable)
                || (held.info.owner.id != self.account
                    && !held.records.contains_key(&key)
                    && held.has_live_records())
            {
                closed.push(*id);
            }
        }
        for id in closed {
            if let Some(held) = self.spaces.remove(&id) {
                let SpaceDto { target, owner, .. } = &held.info;
                self.closed
                    .push(Problem::closed(*target, owner, &VaultError::Seal));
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
                && !held.has_target()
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
