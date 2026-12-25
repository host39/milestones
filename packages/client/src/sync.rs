//! Reading the changes of other devices, and sending those of this one.

use std::collections::{HashMap, HashSet};

use milestones_contracts::sealed::{
    EnvelopeDto, NamesRequest, PersonDto, SaveSealedRequest, SealedChangeDto, SealedRecordDto,
    SpaceDto, SpaceInvitationDto, SpaceTargetDto, SpacesDto,
};
use milestones_contracts::{ListResponse, RoleDto, SharedKindDto};
use milestones_core::domains::sealed::{
    MAX_CHANGES, MAX_INVITATION_TITLE, MAX_SEALED_BODY, RecordKind,
};
use milestones_core::{Invitation, Member, Shared};
use milestones_device::Store;
use milestones_device::rows::DirectGrant;
use milestones_device::spaces::{Placed, Space};
use milestones_middleware::Person;
use milestones_planning::sharing::{SavedNames, role};
use rsauth::vault::{Envelope, Group, Keys, VaultError};
use uuid::Uuid;

use crate::fault::Fault;
use crate::keys::{open, seal};
use crate::problem::Problem;
use crate::server::{Api, Server};
use crate::state::State;

pub(crate) const SEALED: &str = "/api/v1/sealed";
pub(crate) const INVITATION: &str = "invitation";
const PAGE: usize = 1000;
/// A larger request takes the slower route, with the budget for a whole backup.
const MAX_UPLOAD: usize = 8 * 1024 * 1024;
/// Recovery attempts each file independently. Bound the work on one synchronization.
const FILES_PER_SYNC: usize = 16;

/// How changes reach the server.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Upload {
    /// One edit, even when it touches several spaces or thousands of records.
    Action,
    /// A restored backup always gets the longer deadline.
    Whole,
    /// Only for independent repairs and key rotation. Each record is already committed.
    Maintenance,
}

impl Upload {
    /// Choose the route before sending any of an edit. Even a failed retry must never
    /// leave part of the edit on the server.
    fn route(self, count: usize, bytes: usize) -> Result<&'static str, Fault> {
        if bytes > MAX_SEALED_BODY {
            return Err(Fault::rule(
                "This change exceeds 128 MiB encrypted. Nothing was saved.",
                "SEALED_CHANGE_TOO_LARGE",
            ));
        }
        Ok(
            if self == Self::Whole || count > MAX_CHANGES || bytes > MAX_UPLOAD {
                "restore"
            } else {
                "changes"
            },
        )
    }
}

/// What the server has under one ID of a space.
#[derive(Debug)]
struct Kept {
    version: i64,
    /// The key it is sealed with. `None` when it was removed.
    kid: Option<String>,
    /// A valid removal must also be resealed before retiring a private key.
    removal_kid: Option<String>,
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

/// A position before the backup belongs to both histories. A position after the backup
/// can only use the normal rewind when no device has written on the new history yet.
fn diverged(info: &SpaceDto, previous: Option<Uuid>, seq: i64, private: bool) -> bool {
    if previous == Some(info.history) || (previous.is_none() && info.previous_history.is_none()) {
        return false;
    }
    if previous.is_none() || previous != info.previous_history {
        return true;
    }
    seq > info.restore_seq && (!private || info.seq > info.restore_seq)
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

/// A record to seal, or to remove from a space.
struct Outgoing {
    space: Uuid,
    key: RecordKey,
    keep: bool,
}

pub(crate) fn shared(target: SpaceTargetDto) -> Shared {
    match target.kind {
        SharedKindDto::Goal => Shared::Goal(target.id),
        SharedKindDto::Project => Shared::Project(target.id),
    }
}

fn person(person: &PersonDto) -> Option<(Uuid, Person)> {
    let username = person.username.clone()?;
    let name = person.name.clone();
    Some((person.id, Person { name, username }))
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
        self.records.values().any(|kept| kept.kid.is_some())
    }

    /// Projects may move between goals, but a group never changes owner or target.
    fn continues_as(&self, next: &SpaceDto) -> bool {
        self.info.id == next.id
            && self.info.owner.id == next.owner.id
            && self.info.target.map(shared) == next.target.map(shared)
    }

    /// Direct invitations follow the first upload. Before that upload a device may still
    /// have to finish creating an empty space for a project inherited from a shared goal.
    fn ready_to_invite(&self, key: &RecordKey, elsewhere: bool) -> bool {
        self.info.members.iter().all(|member| member.inherited)
            || (!elsewhere && self.live(key).is_some_and(|kept| kept.usable))
    }

    pub fn has_preserved_copy(&self) -> bool {
        self.copy == Copy::Preserved
    }

    /// Never publish a stale shared copy. Only a known private record can be
    /// restored automatically, and a bare historical absence at startup cannot
    /// distinguish an old deletion from a move.
    fn unverified_removal(
        &mut self,
        key: RecordKey,
        record: &SealedRecordDto,
        starting: bool,
    ) -> Option<Resent> {
        let historical = record.content.is_none() && record.removal.is_none();
        let private = !self.is_shared();
        if self.copy == Copy::Whole && (!historical || self.records.contains_key(&key)) {
            self.copy = Copy::Dropped;
        }
        if !(historical && starting)
            && let Some(known) = self.records.get_mut(&key).filter(|kept| kept.usable)
        {
            known.version = record.version;
            if known.kid.is_some() {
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
                kid: None,
                removal_kid: record.removal.as_ref().map(|value| value.kid.clone()),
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
        self.records.get(key).filter(|kept| kept.kid.is_some())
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
        self.check_spaces(&spaces)?;
        self.take_seats(api, &spaces).await?;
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
                let keep =
                    held.info.owner.id == self.account && (restored || held.has_preserved_copy());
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
        self.check_targets();
        self.show_spaces(store);
        self.apply(store);
        self.name_authors(api, store).await?;
        self.circle.save(api, &self.ring).await?;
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

    /// The server says which goal or project a space is for, and everything in that one is sealed
    /// for the people of the space. The records say whether it is true.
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
            let is_own = held.info.owner.id == self.account;
            // For a space of somebody else, every other space counts: what the account writes for
            // the people of one must not reach those of another.
            let is_elsewhere = self.spaces.iter().any(|(other, held)| {
                other != id
                    && (!is_own || held.info.owner.id == self.account)
                    && held.live(&key).is_some_and(|kept| kept.usable)
            });
            if !is_own {
                // A new group can be empty, and a moved target leaves a removal.
                // Do not remember a proposed binding based on unrelated rows alone.
                if is_elsewhere || (!held.records.contains_key(&key) && held.has_live_records()) {
                    closed.push(*id);
                }
            } else if held
                .group
                .as_ref()
                .is_some_and(|group| group.header().members.len() > 1)
            {
                let found = held.live(&key);
                if found.is_some_and(|kept| !kept.usable) {
                    closed.push(*id);
                } else if found.is_none() || is_elsewhere {
                    // Also an end that was interrupted.
                    self.ending.insert(*id);
                }
            } else if !held.ready_to_invite(&key, is_elsewhere) {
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

    async fn name_authors<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
    ) -> Result<(), Fault> {
        let mut accounts: Vec<Uuid> = store.unknown_authors().into_iter().collect();
        accounts.retain(|account| !self.authors.contains_key(account));
        for page in accounts.chunks(PAGE) {
            let request = NamesRequest {
                accounts: page.to_vec(),
            };
            let reply = api
                .send("POST", format!("{SEALED}/names"), &request)
                .await?;
            let found: ListResponse<PersonDto> = serde_json::from_slice(&reply.body)?;
            self.authors.extend(page.iter().map(|id| (*id, None)));
            let found = found.items.iter().filter_map(person);
            self.authors
                .extend(found.map(|(id, name)| (id, Some(name))));
        }
        if !accounts.is_empty() {
            self.show_spaces(store);
        }
        Ok(())
    }

    pub(crate) fn show_spaces(&self, store: &Store) {
        let people = self.spaces.values().flat_map(|held| {
            let members = held.info.members.iter().map(|member| &member.person);
            members.chain([&held.info.owner])
        });
        let people = people.chain(self.inviters.values());
        let me = Person {
            name: self.name.clone(),
            username: self.username.clone(),
        };
        let authors = self.authors.iter();
        store.set_known(
            people.filter_map(person).chain([(self.account, me)]),
            authors.filter_map(|(id, author)| Some((*id, author.clone()?))),
        );
        let mut spaces: Vec<_> = self
            .spaces
            .values()
            .filter(|held| !self.ending.contains(&held.info.id))
            .map(|held| held.space(self.account))
            .collect();
        spaces.sort_by_key(|space| space_order(self.account, space.owner, space.id));
        store.set_spaces(spaces, self.invitations.clone());
    }

    /// Only our own seats and the manager of a group we opened identify a contact.
    /// Another manager's description of an ordinary member cannot supply a saved name.
    fn add_names(
        &self,
        store: &Store,
        group: &Group,
        owner: Uuid,
        target: Shared,
        names: &mut HashMap<(Shared, Uuid), String>,
    ) {
        if self.inbox_unreadable() {
            return;
        }
        let header = group.header();
        let changed = self.circle.trust.changed(header);
        for member in &header.members {
            if changed.contains(&member.account.as_str())
                || !group.members().contains(&member.account)
            {
                continue;
            }
            let Ok(account) = member.account.parse::<Uuid>() else {
                continue;
            };
            if account == self.account
                || (owner != self.account && (!member.manager || account != owner))
            {
                continue;
            }
            if let Some(name) = store.contact_name(self.account, &member.fingerprint) {
                names.insert((target, account), name);
            }
        }
    }

    /// Restrict member labels to this project or goal. Notifications can span projects.
    pub(crate) fn saved_names(&self, store: &Store, requested: Option<Uuid>) -> SavedNames {
        let mut names = HashMap::new();
        for held in self.spaces.values() {
            let (Some(target), Some(group)) = (held.info.target, &held.group) else {
                continue;
            };
            if requested.is_some_and(|id| id != target.id) || self.ending.contains(&held.info.id) {
                continue;
            }
            self.add_names(store, group, held.info.owner.id, shared(target), &mut names);
        }
        names.into()
    }

    /// Fetch pending offers only when requested. A failed inbox must not block opening
    /// or synchronizing the account's own records.
    pub(crate) async fn read_invitations<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
    ) -> Result<SavedNames, Fault> {
        let invitations: Vec<SpaceInvitationDto> =
            api.list(format!("{SEALED}/invitations")).await?;
        let mut shown = Vec::new();
        let mut names = HashMap::new();
        self.invitation_problems.clear();
        self.inviters.clear();
        for invitation in invitations {
            let title = match &invitation.title {
                Some(title) if title.sealed.len() <= MAX_INVITATION_TITLE => {
                    self.title(api, store, &invitation, title, &mut names).await
                }
                _ => None,
            };
            shown.push(Invitation {
                id: invitation.space_id,
                target: shared(invitation.target),
                owner: invitation.owner.id,
                title: title.unwrap_or_else(|| match invitation.target.kind {
                    SharedKindDto::Goal => "An encrypted goal".to_owned(),
                    SharedKindDto::Project => "An encrypted project".to_owned(),
                }),
                role: role(invitation.role),
            });
            self.inviters
                .insert(invitation.space_id, invitation.owner.clone());
        }
        self.invitations = shown;
        self.show_spaces(store);
        if let Err(fault) = self.circle.save(api, &self.ring).await {
            self.stale = true;
            tracing::warn!(code = fault.code(), "client.invitation.unfinished");
        }
        Ok(names.into())
    }

    /// Readable once the person accepted the key of the owner.
    async fn title<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
        invitation: &SpaceInvitationDto,
        title: &EnvelopeDto,
        names: &mut HashMap<(Shared, Uuid), String>,
    ) -> Option<String> {
        let group = self
            .circle
            .preview_group(api, invitation.space_id, invitation.owner.id)
            .await;
        let group = match group {
            Ok(group) => group,
            Err(Fault::Vault(error)) => {
                self.invitation_problems.push(Problem::closed(
                    Some(invitation.target),
                    &invitation.owner,
                    &error,
                ));
                return None;
            }
            Err(_) => return None,
        };
        self.add_names(
            store,
            &group,
            invitation.owner.id,
            shared(invitation.target),
            names,
        );
        let key = group.key(&title.kid).ok()?;
        let envelope = Envelope {
            kid: title.kid.clone(),
            sealed: title.sealed.clone(),
        };
        let json = open(
            &key,
            invitation.space_id,
            INVITATION,
            invitation.target.id,
            1,
            &envelope,
        )
        .ok()?;
        serde_json::from_str::<String>(&json)
            .ok()
            .filter(|name| !name.trim().is_empty() && name.chars().count() <= 160)
    }

    /// Opens what is new in one space.
    async fn read_space<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        info: SpaceDto,
        private: bool,
        file_budget: &mut usize,
    ) -> Result<(), Fault> {
        let id = info.id;
        if self
            .spaces
            .get(&id)
            .is_some_and(|held| !held.continues_as(&info))
        {
            self.closed
                .push(Problem::closed(info.target, &info.owner, &VaultError::Seal));
            if let Some(held) = self.spaces.remove(&id) {
                self.forget(held);
            }
            return Ok(());
        }
        let mut held = match self.spaces.remove(&id) {
            Some(held) if diverged(&info, Some(held.info.history), held.seq, private) => {
                // A competing edit might have the same version as the old one. Read the
                // current server state from zero and never replay the old queue over it.
                self.resent.retain(|lost| lost.space != id);
                self.forget(held);
                let mut fresh = Held::new(info, None);
                fresh.copy = Copy::Preserved;
                fresh
            }
            // The server lost changes, for example with a restored database.
            Some(mut held) if held.seq > info.seq && info.owner.id == self.account => {
                held.start_again();
                Held { info, ..held }
            }
            Some(held) if held.seq > info.seq => {
                self.went_back = true;
                api.0.drop_kept(id).await;
                let group = held.group.clone();
                self.forget(held);
                Held::new(info, group)
            }
            Some(held) => Held { info, ..held },
            None => Held::new(info, None),
        };
        let kid = |held: &Held| Some(held.group.as_ref()?.keys().kid().to_string());
        let known = kid(&held);
        if held.is_shared() && (held.group.is_none() || self.stale) {
            let opened = self.circle.open_group(api, id, held.info.owner.id).await;
            match opened {
                Ok(group) => held.group = Some(group),
                Err(Fault::Vault(error)) => {
                    self.closed
                        .push(Problem::closed(held.info.target, &held.info.owner, &error));
                }
                // An owner can still be finishing creation on another device.
                Err(fault) if fault.is_missing() && held.info.owner.id == self.account => {}
                Err(fault) => {
                    self.spaces.insert(id, held);
                    return Err(fault);
                }
            }
        }
        let result = if held.is_shared() && held.group.is_none() {
            Ok(())
        } else {
            self.read_records(api, &mut held, private, file_budget)
                .await
        };
        if result.is_ok() {
            // A page can include changes made after the space list was read.
            held.info.seq = held.seq;
        }
        if result.is_ok() && known.is_some() && known == kid(&held) {
            held.settled = known;
        }
        if held.group.is_some() || !held.is_shared() {
            self.spaces.insert(id, held);
        }
        result
    }

    async fn read_records<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        held: &mut Held,
        private: bool,
        file_budget: &mut usize,
    ) -> Result<(), Fault> {
        let id = held.info.id;
        let starting = held.seq == 0 && held.records.is_empty() && held.again.is_none();
        let mut earlier = None;
        if held.seq == 0 && held.copy == Copy::Whole {
            let kept = api.0.kept(id).await;
            let is_ahead = kept.last().is_some_and(|last| last.seq > held.info.seq);
            let fork = kept.last().is_some_and(|last| {
                self.went_back |= last
                    .cached_history
                    .is_some_and(|history| history != held.info.history);
                diverged(&held.info, last.cached_history, last.seq, private)
            });
            if fork {
                self.went_back = true;
                held.copy = Copy::Preserved;
                earlier = Some(kept);
            } else if is_ahead && held.info.owner.id != self.account {
                self.went_back = true;
                api.0.drop_kept(id).await;
            } else if held.again.is_none() {
                self.open_page(api, held, &kept, starting).await?;
                if is_ahead {
                    held.start_again();
                }
            }
        }
        while held.seq < held.info.seq {
            let after = held.seq;
            let path = format!("{SEALED}/spaces/{id}/records?after={after}&limit={PAGE}");
            let mut page: Vec<SealedRecordDto> = api.list(path).await?;
            if page.is_empty() {
                break;
            }
            if held.copy == Copy::Whole
                && id == self.account
                && page.iter().any(|record| {
                    record.kind == RecordKind::Inbox.as_str() && record.content.is_none()
                })
            {
                // Keep the last sealed copy until the account can be read again.
                held.copy = Copy::Dropped;
            }
            // Verify removals before overwriting the last local copy.
            self.open_page(api, held, &page, starting).await?;
            if held.copy == Copy::Whole {
                for record in &mut page {
                    record.cached_history = Some(held.info.history);
                }
                api.0.keep(id, &page).await;
            }
        }
        // Successful replays of other rows advance the restored server. On a
        // restart this looks like a fork, so do not resend anything automatically.
        // Still name attachments missing from the restored records.
        if *file_budget > 0
            && held.info.owner.id == self.account
            && held.has_preserved_copy()
            && !held.earlier_files.finished
        {
            let rows = match earlier {
                Some(rows) => rows,
                None => api.0.kept(id).await,
            };
            self.read_earlier_files(held, &rows, file_budget);
        }
        if let Some(found) = held.again.take() {
            self.went_back = true;
            held.records.retain(|key, kept| {
                if found.contains(key) {
                    return true;
                }
                let is_lost = kept.usable;
                if is_lost {
                    kept.version = 0;
                    self.resent.push(Resent {
                        space: id,
                        key: *key,
                        version: 0,
                        missing: false,
                    });
                }
                is_lost
            });
        }
        Ok(())
    }

    /// The key of a record. A key that is not known yet may have come with a change of the group
    /// or a replacement of the account's key since.
    async fn find_key<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        held: &mut Held,
        kid: &str,
    ) -> Result<Result<Keys, VaultError>, Fault> {
        if let Ok(keys) = held.key(self, kid) {
            return Ok(Ok(keys));
        }
        let space = held.info.id;
        let lookup = (space, kid.to_owned());
        if self.unknown.contains(&lookup) {
            return Ok(Err(VaultError::OtherKey));
        }
        if held.is_shared() {
            match self.circle.open_group(api, space, held.info.owner.id).await {
                Ok(group) => held.group = Some(group),
                Err(Fault::Vault(error)) => return Ok(Err(error)),
                Err(fault) => return Err(fault),
            }
        } else {
            self.require_current_key(api).await?;
        }
        let key = held.key(self, kid);
        if matches!(key, Err(VaultError::OtherKey)) {
            self.unknown.insert(lookup);
        }
        Ok(key)
    }

    async fn open_page<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        held: &mut Held,
        page: &[SealedRecordDto],
        starting: bool,
    ) -> Result<(), Fault> {
        let space = held.info.id;
        for record in page {
            let Ok(kind) = record.kind.parse::<RecordKind>() else {
                return Err(Fault::Answer(format!("unknown kind {}", record.kind)));
            };
            if (kind == RecordKind::Chat && held.is_shared())
                || (kind == RecordKind::Inbox
                    && (space != self.account || record.id != self.account))
            {
                // An account's private records never come from a group, including removals.
                held.seq = held.seq.max(record.seq);
                continue;
            }
            if record.version < 1 {
                return Err(Fault::Answer("invalid record version".to_owned()));
            }
            let key = (kind.as_str(), record.id);
            if let Some(found) = &mut held.again {
                found.insert(key);
            }
            let removing = record.content.is_none() || record.removal.is_some();
            if let Some(known) = held.records.get_mut(&key) {
                // A local write has already been checked. An unconfirmed removal still
                // needs verification before it can replace the cached envelope.
                if known.version == record.version && !removing {
                    if known.kid.is_none() {
                        self.went_back = true;
                        if held.copy == Copy::Whole {
                            held.copy = Copy::Dropped;
                        }
                    }
                    held.seq = held.seq.max(record.seq);
                    continue;
                }
                if known.version > record.version {
                    self.went_back = true;
                    if known.usable && held.info.owner.id == self.account {
                        held.copy = Copy::Outdated;
                        known.version = record.version;
                        self.resent.push(Resent {
                            space,
                            key,
                            version: record.version,
                            missing: false,
                        });
                        held.seq = held.seq.max(record.seq);
                        continue;
                    }
                }
            }
            if kind == RecordKind::Inbox && removing {
                // An inbox is updated in place and never removed while encryption is on.
                if let Some(known) = held
                    .records
                    .get_mut(&key)
                    .filter(|kept| kept.usable && kept.kid.is_some())
                {
                    known.version = record.version;
                    self.resent.push(Resent {
                        space,
                        key,
                        version: record.version,
                        missing: false,
                    });
                    self.went_back = true;
                } else {
                    held.records.insert(
                        key,
                        Kept {
                            version: record.version,
                            kid: None,
                            removal_kid: None,
                            usable: false,
                        },
                    );
                }
                held.seq = held.seq.max(record.seq);
                continue;
            }
            let content = match (&record.content, &record.removal) {
                (Some(envelope), None) | (None, Some(envelope)) => self
                    .find_key(api, held, &envelope.kid)
                    .await?
                    .and_then(|keys| {
                        if held.is_shared() && held.has_former_key(self, &envelope.kid) {
                            return Err(VaultError::OtherKey);
                        }
                        open_record(&keys, space, record)
                    })
                    .and_then(|plain| match (removing, plain.as_str()) {
                        (true, "null") => Ok(None),
                        (true, _) | (false, "null") => Err(VaultError::Damaged),
                        (false, _) => Ok(Some(plain)),
                    }),
                _ => Err(VaultError::Damaged),
            };
            held.seq = held.seq.max(record.seq);
            if removing && content.is_err() {
                self.went_back = true;
                if let Some(repair) = held.unverified_removal(key, record, starting) {
                    self.resent.push(repair);
                }
                continue;
            }
            let kept = Kept {
                version: record.version,
                kid: record.content.as_ref().map(|content| content.kid.clone()),
                removal_kid: record.removal.as_ref().map(|content| content.kid.clone()),
                usable: content.is_ok(),
            };
            held.records.insert(key, kept);
            match content {
                Ok(content) => self.unapplied.push(Opened {
                    space,
                    owner: held.info.owner.id,
                    key,
                    content,
                }),
                Err(error) => {
                    tracing::warn!(kind = key.0, record_id = %key.1, %error, "client.record.unreadable");
                }
            }
        }
        Ok(())
    }

    fn is_elsewhere(&self, space: Uuid, owner: Uuid, key: &RecordKey) -> bool {
        self.spaces.iter().any(|(id, held)| {
            *id != space
                && (owner != self.account || held.info.owner.id == owner)
                && held.live(key).is_some_and(|kept| kept.usable)
        })
    }

    fn owned_keys(&self) -> HashSet<RecordKey> {
        self.spaces
            .values()
            .filter(|held| held.info.owner.id == self.account)
            .flat_map(|held| held.records.keys().copied())
            .collect()
    }

    /// Puts what was read into the store.
    fn apply(&mut self, store: &Store) {
        // Only the last version of a record counts.
        let mut owned = self.owned_keys();
        let mut pending = std::mem::take(&mut self.unapplied);
        owned.extend(
            pending
                .iter()
                .filter(|item| item.owner == self.account)
                .map(|item| item.key),
        );
        for held in self
            .spaces
            .values_mut()
            .filter(|held| held.info.owner.id != self.account)
        {
            for (key, kept) in &mut held.records {
                if owned.contains(key) {
                    kept.usable = false;
                }
            }
        }
        pending.sort_by_key(|item| space_order(self.account, item.owner, item.space));
        let mut last: HashMap<(Uuid, RecordKey), Option<String>> = HashMap::new();
        let mut order = Vec::new();
        for item in pending {
            if item.owner != self.account && owned.contains(&item.key) {
                continue;
            }
            // A cached row can predate a legitimate deletion or move made before
            // removal envelopes were required. Keep its sealed copy out of the replay.
            if item.content.is_some()
                && self
                    .spaces
                    .get(&item.space)
                    .and_then(|held| held.records.get(&item.key))
                    .is_some_and(|kept| {
                        !kept.usable && kept.kid.is_none() && kept.removal_kid.is_none()
                    })
            {
                continue;
            }
            order.push((item.space, item.owner, item.key));
            last.insert((item.space, item.key), item.content);
        }
        let mut rows = Vec::new();
        let mut removals = Vec::new();
        let mut contested = Vec::new();
        for (space, owner, key) in order {
            match last.remove(&(space, key)) {
                None => {}
                Some(None) => {
                    if !self.is_elsewhere(space, owner, &key) {
                        rows.push((space, key, None));
                    }
                    removals.push((space, key));
                }
                Some(content) if self.is_shared(space) && self.is_elsewhere(space, owner, &key) => {
                    contested.push((space, key, content));
                }
                Some(content) => rows.push((space, key, content)),
            }
        }
        self.load(store, &rows);

        // Someone removed a dependency from one of the two projects it connects.
        let mut rows: Vec<_> = removals
            .into_iter()
            .filter(|(space, key)| {
                key.0 == RecordKind::Dependency.as_str() && self.is_at_home(store, *space, key)
            })
            .map(|(space, key)| (space, key, None))
            .collect();
        for (space, key, content) in contested {
            if self.is_at_home(store, space, &key) {
                rows.push((space, key, content));
            } else {
                self.refuse(space, &key);
            }
        }
        self.load(store, &rows);
        self.refuse_strangers(store);
    }

    /// Whoever may write to a shared space could also put something there that is not in it.
    fn refuse_strangers(&mut self, store: &Store) {
        let mut strangers = Vec::new();
        for (space, held) in self.spaces.iter().filter(|(_, held)| held.is_shared()) {
            for (key, kept) in &held.records {
                if kept.kid.is_some()
                    && kept.usable
                    && !self.is_elsewhere(*space, held.info.owner.id, key)
                    && !self.is_at_home(store, *space, key)
                {
                    strangers.push((*space, *key, None));
                }
            }
        }
        self.load(store, &strangers);
        for (space, key, _) in strangers {
            self.refuse(space, &key);
        }
    }

    fn load(&mut self, store: &Store, rows: &[(Uuid, RecordKey, Option<String>)]) {
        for (space, key, content) in rows {
            let content = content.as_deref().map(str::as_bytes);
            if let Err(error) = store.load([(key.0, key.1, content)]) {
                tracing::warn!(kind = key.0, record_id = %key.1, %error, "client.record.invalid");
                self.refuse(*space, key);
            }
        }
    }

    fn is_shared(&self, space: Uuid) -> bool {
        self.spaces.get(&space).is_some_and(Held::is_shared)
    }

    fn is_at_home(&self, store: &Store, space: Uuid, key: &RecordKey) -> bool {
        // What is in a space that ends goes back to the account.
        let home = if self.ending.contains(&space) {
            self.account
        } else {
            space
        };
        self.spaces
            .get(&space)
            .is_some_and(|held| store.belongs(key.0, key.1, home, held.info.owner.id))
    }

    fn refuse(&mut self, space: Uuid, key: &RecordKey) {
        if let Some(kept) = self
            .spaces
            .get_mut(&space)
            .and_then(|held| held.records.get_mut(key))
        {
            tracing::warn!(kind = key.0, record_id = %key.1, "client.record.refused");
            kept.usable = false;
        }
    }

    fn unavailable_grants() -> Fault {
        Fault::rule(
            "Your saved sharing decisions couldn’t be read. Sync again before changing access.",
            "SHARING_UNAVAILABLE",
        )
    }

    pub(crate) fn require_grants(&self) -> Result<(), Fault> {
        let held = self
            .spaces
            .get(&self.account)
            .ok_or_else(Self::unavailable_grants)?;
        if held
            .records
            .get(&(RecordKind::Inbox.as_str(), self.account))
            .is_some_and(|kept| !kept.usable)
        {
            return Err(Self::unavailable_grants());
        }
        Ok(())
    }

    /// Save just the owner's decision before changing a membership. Never move shared
    /// records while a removal still needs to change the group's key.
    pub(crate) async fn save_grant<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
        space: Uuid,
        member: Uuid,
        grant: DirectGrant,
        projects: &[Uuid],
    ) -> Result<(), Fault> {
        self.require_grants()?;
        if !store.changed().is_empty()
            || self
                .spaces
                .get(&space)
                .is_none_or(|held| !held.is_shared() || held.info.owner.id != self.account)
        {
            return Err(Self::unavailable_grants());
        }
        store.decide_grant(self.account, space, member, grant, projects)?;
        let change = Outgoing {
            space: self.account,
            key: (RecordKind::Inbox.as_str(), self.account),
            keep: true,
        };
        self.send_all(api, store, &[change], Upload::Action).await?;
        store.confirm();
        Ok(())
    }

    /// Sends what this device changed, and moves records to the spaces they belong in.
    ///
    /// On an error the caller undoes the change and pulls: the answer may have been lost.
    pub async fn push<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
        upload: Upload,
    ) -> Result<(), Fault> {
        let mut shared = self
            .spaces
            .values()
            .filter(|held| held.is_shared() && held.info.role == RoleDto::Owner)
            .peekable();
        if shared.peek().is_some() {
            let removed = shared
                .flat_map(|held| &held.records)
                .filter_map(|(key, kept)| {
                    (key.0 == RecordKind::Work.as_str() && kept.kid.is_none()).then_some(key.1)
                });
            store.separate_links(self.account, removed)?;
        }
        let mut outgoing = self.outgoing(store)?;
        // A record that moves is added first, so that it is never missing on the server. A project
        // leaves its old space before its tasks do: without it, nobody shows the rest.
        outgoing.sort_by_key(|change| {
            (
                !change.keep,
                change.key.0 != RecordKind::WorkLinks.as_str(),
                change.key.0 != RecordKind::Project.as_str(),
            )
        });
        self.send_all(api, store, &outgoing, upload).await?;
        store.confirm();
        Ok(())
    }

    async fn send_all<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
        outgoing: &[Outgoing],
        upload: Upload,
    ) -> Result<(), Fault> {
        if outgoing.is_empty() {
            return Ok(());
        }
        let mut batch = SaveSealedRequest {
            changes: Vec::new(),
        };
        let empty = serde_json::to_vec(&batch)?.len();
        let mut size = empty;
        for change in outgoing {
            let Some(mut sealed) = self.seal(store, change)? else {
                continue;
            };
            // Count the actual JSON, including IDs, tombstones and the commas between records.
            let mut length = serde_json::to_vec(&sealed)?.len();
            if upload == Upload::Maintenance
                && !batch.changes.is_empty()
                && (batch.changes.len() == MAX_CHANGES || size + 1 + length > MAX_UPLOAD)
            {
                self.send(api, batch, "changes").await?;
                // Refresh the position and byte count after the preceding batch.
                sealed.expected_seq = self.expected_position(change);
                length = serde_json::to_vec(&sealed)?.len();
                batch = SaveSealedRequest {
                    changes: Vec::new(),
                };
                size = empty;
            }
            size += length + usize::from(!batch.changes.is_empty());
            upload.route(batch.changes.len() + 1, size)?;
            batch.changes.push(sealed);
        }
        if !batch.changes.is_empty() {
            let route = upload.route(batch.changes.len(), size)?;
            self.send(api, batch, route).await?;
        }
        for held in self.spaces.values_mut() {
            for kept in held.records.values_mut() {
                kept.version = kept.version.abs();
            }
        }
        Ok(())
    }

    /// Sends what the server lost, for example because it was restored from a backup.
    pub async fn send_again<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
    ) -> Result<(), Fault> {
        let mut outgoing = Vec::new();
        let mut files = Vec::new();
        let mut pending = Vec::new();
        let mut seen = HashSet::new();
        for lost in &self.resent {
            if !seen.insert((lost.space, lost.key, lost.version)) {
                continue;
            }
            let shareable = !self.is_shared(lost.space)
                || store.may_reshare(lost.key.0, lost.key.1, lost.space);
            let elsewhere = lost.space == self.account
                && self.is_elsewhere(lost.space, self.account, &lost.key);
            let Some(held) = self.spaces.get_mut(&lost.space) else {
                continue;
            };
            let kept = held.records.get(&lost.key);
            let keep = kept.is_some_and(|kept| kept.kid.is_some());
            if !kept.is_some_and(|kept| kept.usable && kept.version == lost.version)
                || (keep && (!store.has(lost.key.0, lost.key.1) || !shareable || elsewhere))
            {
                // A competing edit, or an answer lost on this device. A version alone does
                // not prove that the server has the bytes in the old copy.
                held.copy = Copy::Preserved;
                continue;
            }
            let change = Outgoing {
                space: lost.space,
                key: lost.key,
                keep,
            };
            if keep && lost.key.0 == RecordKind::Attachment.as_str() {
                if !lost.missing && files.len() < FILES_PER_SYNC {
                    files.push((*lost, change));
                } else {
                    pending.push(*lost);
                }
            } else {
                outgoing.push(change);
            }
        }
        if !outgoing.is_empty() {
            self.send_all(api, store, &outgoing, Upload::Maintenance)
                .await?;
        }
        for (mut lost, file) in files {
            match self
                .send_all(api, store, &[file], Upload::Maintenance)
                .await
            {
                Ok(()) => {}
                Err(error) if error.code() == "FILE_MISSING" => {
                    lost.missing = true;
                    // A later file request can fail before the pending queue is saved.
                    // Keep the confirmed result on the current queue for that retry.
                    if let Some(queued) = self.resent.iter_mut().find(|queued| {
                        (queued.space, queued.key, queued.version)
                            == (lost.space, lost.key, lost.version)
                    }) {
                        queued.missing = true;
                    }
                    pending.push(lost);
                }
                Err(error) => return Err(error),
            }
        }
        self.resent = pending;
        for held in self.spaces.values_mut() {
            if held.copy == Copy::Outdated
                && !self.resent.iter().any(|lost| lost.space == held.info.id)
            {
                api.0.drop_kept(held.info.id).await;
                held.copy = Copy::Dropped;
            }
        }
        Ok(())
    }

    /// Forgets which records this device sent, so that the next pull reads them again.
    pub fn distrust_sent(&mut self) {
        for held in self.spaces.values_mut() {
            // Version zero is a recovery candidate whose first upload has not been acknowledged.
            held.records.retain(|_, kept| kept.version >= 0);
        }
    }

    fn read_earlier_files(&self, held: &mut Held, rows: &[SealedRecordDto], budget: &mut usize) {
        let snapshot = rows.last().map(|row| (row.seq, row.cached_history));
        if snapshot.is_none()
            || (held.earlier_files.snapshot.is_some() && held.earlier_files.snapshot != snapshot)
        {
            // Another tab may have replaced the retained copy. Do not mix its
            // attachment names with the ones already read from this copy.
            held.earlier_files.finished = true;
            return;
        }
        held.earlier_files.snapshot = snapshot;
        let after = held.earlier_files.after;
        let kind = RecordKind::Attachment.as_str();
        for row in rows.iter().filter(|row| row.seq > after) {
            if row.kind != kind
                || row.file_id.is_none()
                || held.records.contains_key(&(kind, row.id))
            {
                continue;
            }
            if *budget == 0 {
                return;
            }
            *budget -= 1;
            held.earlier_files.after = row.seq;
            if let Some(file) = self.earlier_file(held, row) {
                held.earlier_files.names.push(file);
            }
        }
        held.earlier_files.finished = true;
    }

    fn earlier_file(&self, held: &Held, row: &SealedRecordDto) -> Option<(Uuid, String)> {
        let keys = held.key(self, &row.content.as_ref()?.kid).ok()?;
        let plain = open_record(&keys, held.info.id, row).ok()?;
        let previous = Store::default();
        previous
            .load([(row.kind.as_str(), row.id, Some(plain.as_bytes()))])
            .ok()?;
        if !previous.belongs(&row.kind, row.id, held.info.id, self.account)
            || previous.content(&row.kind, row.id).ok()??.file != row.file_id
        {
            return None;
        }
        Some((row.id, previous.attachment_name(row.id)?))
    }

    pub fn missing_files(&self, store: &Store) -> Vec<Problem> {
        let kind = RecordKind::Attachment.as_str();
        let earlier = self
            .spaces
            .values()
            .filter(|held| held.info.owner.id == self.account && held.has_preserved_copy())
            .flat_map(|held| {
                held.earlier_files.names.iter().filter(move |(id, _)| {
                    !store.has(kind, *id) && !held.records.contains_key(&(kind, *id))
                })
            })
            .map(|(_, name)| name.clone());
        self.resent
            .iter()
            .filter(|lost| lost.missing)
            .filter_map(|lost| store.attachment_name(lost.key.1))
            .chain(earlier)
            .map(Problem::missing_file)
            .collect()
    }

    pub fn require_recovered(&self) -> Result<(), Fault> {
        if !self.resent.is_empty()
            || self
                .spaces
                .values()
                .any(|held| held.copy == Copy::Preserved)
        {
            return Err(Fault::rule(
                "Some records still need recovery. Keep this device’s copy before changing encryption.",
                "RECOVERY_PENDING",
            ));
        }
        Ok(())
    }

    /// Never offer the account's private recovery action for a shared space or while
    /// an interrupted replay still needs the old copy.
    pub fn private_fork(&self) -> Option<Uuid> {
        let held = self.spaces.get(&self.account)?;
        (held.copy == Copy::Preserved && !self.resent.iter().any(|lost| lost.space == self.account))
            .then_some(held.info.history)
    }

    pub fn accepted_server_copy(&mut self) {
        if let Some(held) = self.spaces.get_mut(&self.account) {
            // This session already read the current history. Rebuild a complete cache
            // from zero at the next unlock, never an incremental fragment.
            held.copy = Copy::Dropped;
        }
    }

    fn outgoing(&self, store: &Store) -> Result<Vec<Outgoing>, Fault> {
        let shares = self
            .spaces
            .values()
            .any(|held| held.is_shared() && held.info.role == RoleDto::Owner);
        let owned_keys = self.owned_keys();
        let changed = store.changed();
        let dirty: HashSet<RecordKey> = changed.iter().map(|row| (row.kind, row.id)).collect();
        let rows: Vec<Placed> = if shares { store.placed() } else { changed };
        let mut seen: HashSet<RecordKey> = HashSet::with_capacity(rows.len());
        let mut outgoing = Vec::new();
        for row in rows {
            let key = (row.kind, row.id);
            seen.insert(key);
            let ends = |id| self.ending.contains(id);
            let homes = match row.spaces {
                Some(homes) => homes,
                // What it hangs on is gone, but the space it is in ends.
                None if self
                    .spaces
                    .iter()
                    .any(|(id, held)| ends(id) && held.live(&key).is_some()) =>
                {
                    vec![self.account]
                }
                None => continue,
            };
            let is_dirty = dirty.contains(&key);
            for (id, held) in &self.spaces {
                if held.info.owner.id != self.account && owned_keys.contains(&key) {
                    continue;
                }
                let wanted = homes.contains(id);
                if held.live(&key).is_some_and(|kept| !kept.usable) {
                    if is_dirty
                        && (wanted
                            || homes.is_empty()
                                && store.belongs(key.0, key.1, *id, held.info.owner.id))
                    {
                        return Err(Fault::rule(
                            "This device could not read the latest version. Try again after it syncs.",
                            "ENCRYPTED_RECORD_UNREADABLE",
                        ));
                    }
                    continue;
                }
                let live = held.live(&key).is_some_and(|kept| kept.usable || ends(id));
                let owns = held.info.role == RoleDto::Owner;
                let differs = if wanted { is_dirty || !live } else { live };
                if (is_dirty || owns) && differs {
                    outgoing.push(Outgoing {
                        space: *id,
                        key,
                        keep: wanted,
                    });
                }
            }
        }
        // Rows that are gone, also those that another member removed from one of two spaces.
        for (id, held) in &self.spaces {
            let owns = shares && held.info.role == RoleDto::Owner;
            let gone = held.records.iter().filter(|(key, kept)| {
                kept.kid.is_some()
                    && kept.usable
                    && !seen.contains(*key)
                    && (owns || dirty.contains(*key))
            });
            outgoing.extend(gone.map(|(key, _)| Outgoing {
                space: *id,
                key: *key,
                keep: false,
            }));
        }
        Ok(outgoing)
    }

    fn expected_position(&self, change: &Outgoing) -> Option<i64> {
        let held = self.spaces.get(&change.space)?;
        let kind = change.key.0.parse::<RecordKind>().ok()?;
        (held.is_shared() && kind.requires_position(!change.keep)).then_some(held.info.seq)
    }

    fn seal(&self, store: &Store, change: &Outgoing) -> Result<Option<SealedChangeDto>, Fault> {
        let Some(held) = self.spaces.get(&change.space) else {
            return Ok(None);
        };
        let (kind, id) = change.key;
        if change.keep && held.sharing_pending {
            return Err(Fault::rule(
                "Refresh to finish updating access before sending more work to this space.",
                "SHARING_UNAVAILABLE",
            ));
        }
        if kind == RecordKind::Inbox.as_str()
            || (held.is_shared() && held.info.owner.id == self.account)
        {
            self.require_grants()?;
        }
        let version = held
            .records
            .get(&change.key)
            .map_or(0, |kept| kept.version)
            .checked_add(1)
            .ok_or_else(|| Fault::Answer("record version too large".to_owned()))?;
        let row = change
            .keep
            .then(|| store.content(kind, id))
            .transpose()?
            .flatten();
        if change.keep && row.is_none() {
            return Err(Fault::Answer(format!("the {kind} {id} is missing")));
        }
        let file_id = row.as_ref().and_then(|row| row.file);
        let removing = row.is_none();
        let plain = match row {
            Some(row) => {
                String::from_utf8(row.bytes).map_err(|error| Fault::Answer(error.to_string()))?
            }
            None => "null".to_owned(),
        };
        let Envelope { kid, sealed } =
            seal(held.current(self), change.space, kind, id, version, &plain)?;
        let envelope = EnvelopeDto { kid, sealed };
        let (content, removal) = if removing {
            (None, Some(envelope))
        } else {
            (Some(envelope), None)
        };
        Ok(Some(SealedChangeDto {
            space_id: change.space,
            expected_seq: self.expected_position(change),
            history: held.info.history,
            kind: kind.to_owned(),
            id,
            version,
            content,
            removal,
            file_id,
        }))
    }

    async fn send<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        request: SaveSealedRequest,
        route: &str,
    ) -> Result<(), Fault> {
        api.send("POST", format!("{SEALED}/{route}"), &request)
            .await?;
        if !self.resent.is_empty() {
            // A person may remove a missing attachment. Acknowledge that choice only once
            // the tombstone has committed, never on a refused write or a lost response.
            let removed: HashSet<_> = request
                .changes
                .iter()
                .filter(|change| {
                    change.kind == RecordKind::Attachment.as_str() && change.content.is_none()
                })
                .map(|change| (change.space_id, change.id))
                .collect();
            self.resent.retain(|lost| {
                lost.key.0 != RecordKind::Attachment.as_str()
                    || !removed.contains(&(lost.space, lost.key.1))
            });
        }
        for change in request.changes {
            let Ok(kind) = change.kind.parse::<RecordKind>() else {
                continue;
            };
            if let Some(held) = self.spaces.get_mut(&change.space_id) {
                // Account for earlier batches of this operation without advancing
                // the read cursor past records missing from the local cache.
                held.info.seq = held.info.seq.saturating_add(1);
                held.records.insert(
                    (kind.as_str(), change.id),
                    Kept {
                        // Maintenance can span requests. See `distrust_sent`.
                        version: -change.version,
                        kid: change.content.map(|content| content.kid),
                        removal_kid: change.removal.map(|content| content.kid),
                        usable: true,
                    },
                );
            }
        }
        Ok(())
    }

    /// Seals the records again that are still under a replaced key of the account.
    pub async fn reseal<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
    ) -> Result<(), Fault> {
        // A missing file may still depend on a previous key. Never retire it during recovery.
        if self.require_recovered().is_err() {
            return Ok(());
        }
        let current = self.ring.current.kid().to_string();
        let Some(held) = self.spaces.get(&self.account) else {
            return Ok(());
        };
        let old: Vec<Outgoing> = held
            .records
            .iter()
            .filter(|(_, kept)| {
                kept.usable
                    && kept
                        .kid
                        .as_ref()
                        .or(kept.removal_kid.as_ref())
                        .is_some_and(|kid| *kid != current)
            })
            .map(|(key, kept)| Outgoing {
                space: self.account,
                key: *key,
                keep: kept.kid.is_some(),
            })
            .collect();
        self.send_all(api, store, &old, Upload::Maintenance).await?;
        // The rest does not open with any key.
        self.ring.retire();
        self.settled = Some(current);
        Ok(())
    }

    /// Everything that is live in the account's own space.
    pub fn own_records(&self) -> Vec<RecordKey> {
        let held = self.spaces.get(&self.account);
        held.into_iter()
            .flat_map(|held| &held.records)
            .filter(|(_, kept)| kept.kid.is_some())
            .map(|(key, _)| *key)
            .collect()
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
            let count = held
                .records
                .iter()
                .filter(|((kind, _), kept)| {
                    !kept.usable
                        && (*kind == RecordKind::Inbox.as_str()
                            || kept.kid.is_some()
                            || kept.removal_kid.is_some())
                })
                .count();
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
                if kept.kid.is_some() && !kept.usable {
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
                    if kept.kid.is_some() && kept.usable {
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

pub(crate) fn open_record(
    keys: &Keys,
    space: Uuid,
    record: &SealedRecordDto,
) -> Result<String, VaultError> {
    let content = record
        .content
        .as_ref()
        .or(record.removal.as_ref())
        .ok_or(VaultError::Damaged)?;
    let envelope = Envelope {
        kid: content.kid.clone(),
        sealed: content.sealed.clone(),
    };
    open(
        keys,
        space,
        &record.kind,
        record.id,
        record.version,
        &envelope,
    )
}

/// The title of a goal or a project header, wherever the row keeps it.
pub(crate) fn read_title(content: &[u8]) -> Option<String> {
    let content: serde_json::Value = serde_json::from_slice(content).ok()?;
    let row = content.get("header").unwrap_or(&content);
    let title = row.get("title").or_else(|| row.get("fields")?.get("title"));
    title?.as_str().map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use jiff::Timestamp;
    use milestones_contracts::sealed::SpaceMemberDto;
    use milestones_core::{Goal, Record};
    use rsauth::vault::Keys;

    use super::*;
    use crate::keys::{Circle, Ring};

    #[test]
    fn matching_foreign_rows_cannot_replace_or_remove_an_owned_goal() {
        let owner = Uuid::from_u128(1);
        let guest = Uuid::from_u128(2);
        let owned_space = Uuid::from_u128(3);
        let foreign_space = Uuid::from_u128(4);
        let record = Record::new(owner, None, Timestamp::UNIX_EPOCH).expect("goal record");
        let key = ("goal", record.id());
        let store = Store::default();
        let ring = Ring::new(Keys::generate(&mut crate::random), &[]).expect("keys");
        let circle = Circle::new(&owner.to_string()).expect("sharing identity");
        let mut state = State::new(owner, ring, 1, circle);
        for (space, account, target, role) in [
            (owned_space, owner, record.id(), RoleDto::Owner),
            (foreign_space, guest, Uuid::from_u128(5), RoleDto::Viewer),
        ] {
            let mut held = Held::new(
                SpaceDto {
                    id: space,
                    owner: PersonDto {
                        id: account,
                        name: String::new(),
                        username: None,
                    },
                    target: Some(SpaceTargetDto {
                        kind: SharedKindDto::Goal,
                        id: target,
                        goal_id: None,
                    }),
                    role,
                    seq: 1,
                    history: Uuid::nil(),
                    previous_history: None,
                    restore_seq: 0,
                    members: Vec::new(),
                },
                None,
            );
            held.records.insert(
                key,
                Kept {
                    version: 1,
                    kid: Some(space.to_string()),
                    removal_kid: None,
                    usable: true,
                },
            );
            state.spaces.insert(space, held);
        }
        state.show_spaces(&store);
        let goal =
            |title| serde_json::to_string(&Goal::new(record, title).expect("goal")).expect("JSON");
        state.unapplied = vec![
            Opened {
                space: foreign_space,
                owner: guest,
                key,
                content: Some(goal("Other space")),
            },
            Opened {
                space: owned_space,
                owner,
                key,
                content: Some(goal("My goal")),
            },
        ];
        state.apply(&store);
        let contents = || {
            store
                .content(key.0, key.1)
                .expect("goal")
                .expect("kept")
                .bytes
        };
        assert_eq!(read_title(&contents()).as_deref(), Some("My goal"));
        assert!(!state.spaces[&foreign_space].records[&key].usable);

        state.unapplied.push(Opened {
            space: foreign_space,
            owner: guest,
            key,
            content: None,
        });
        state.apply(&store);
        assert_eq!(read_title(&contents()).as_deref(), Some("My goal"));
    }

    #[test]
    fn one_edit_takes_one_route_or_is_refused_before_sending() {
        let route = |count, bytes| Upload::Action.route(count, bytes).expect("fits");
        assert_eq!(route(MAX_CHANGES, MAX_UPLOAD), "changes");
        assert_eq!(route(MAX_CHANGES + 1, 200_000), "restore");
        assert_eq!(route(10, MAX_UPLOAD + 1), "restore");
        assert_eq!(route(1200, MAX_SEALED_BODY), "restore");
        assert_eq!(Upload::Whole.route(1, 1).expect("restore"), "restore");
        let refused = Upload::Action.route(1200, MAX_SEALED_BODY + 1);
        assert_eq!(
            refused.expect_err("too large").code(),
            "SEALED_CHANGE_TOO_LARGE"
        );
    }

    fn project() -> Held {
        let info = SpaceDto {
            id: Uuid::from_u128(1),
            history: Uuid::from_u128(8),
            previous_history: None,
            restore_seq: 0,
            owner: PersonDto {
                id: Uuid::from_u128(2),
                name: "Owner".to_owned(),
                username: None,
            },
            role: RoleDto::Owner,
            members: Vec::new(),
            seq: 0,
            target: Some(SpaceTargetDto {
                kind: SharedKindDto::Project,
                id: Uuid::from_u128(3),
                goal_id: None,
            }),
        };
        Held::new(info, None)
    }

    fn live_record() -> Kept {
        Kept {
            version: 1,
            kid: Some("current".to_owned()),
            removal_kid: None,
            usable: true,
        }
    }

    #[test]
    fn a_legacy_removal_keeps_an_earlier_copy_available_for_review() {
        let mut held = project();
        held.copy = Copy::Preserved;
        let key = ("work", Uuid::from_u128(4));
        held.records.insert(key, live_record());
        let marker = SealedRecordDto {
            cached_history: None,
            kind: key.0.to_owned(),
            id: key.1,
            version: 2,
            seq: 2,
            content: None,
            removal: None,
            file_id: None,
        };
        assert!(held.unverified_removal(key, &marker, false).is_none());
        assert!(held.has_preserved_copy());
        assert!(!held.records[&key].usable);
    }

    #[test]
    fn a_saved_name_follows_the_confirmed_group_key() {
        let mut held = project();
        let owner = held.info.owner.id;
        let contact = Uuid::from_u128(4);
        let account = contact.to_string();
        let ring = Ring::new(Keys::generate(&mut crate::random), &[]).expect("keys");
        let mut circle = Circle::new(&owner.to_string()).expect("owner");
        let key = Circle::new(&account).expect("contact").identity.public();
        circle.trust.accept(&account, &key, true).expect("accepted");
        let fingerprint = key.fingerprint(&account).expect("fingerprint");
        let seats = [
            rsauth::vault::Seat {
                account: owner.to_string(),
                key: circle.identity.public(),
                manager: true,
            },
            rsauth::vault::Seat {
                account: account.clone(),
                key,
                manager: false,
            },
        ];
        let (group, _) = circle
            .identity
            .create_group(
                &mut crate::random,
                &ring.current,
                &mut circle.trust,
                &held.info.id.to_string(),
                &seats,
            )
            .expect("group");
        held.group = Some(group);
        let mut state = State::new(owner, ring, 1, circle);
        let id = held.info.target.expect("target").id;
        state.spaces.insert(held.info.id, held);
        let store = Store::default();
        assert!(state.saved_names(&store, Some(id)).is_empty());
        store
            .remember_contact(owner, fingerprint, "Morgan".to_owned())
            .expect("remembered");
        let names = state.saved_names(&store, Some(id));
        assert_eq!(names[&(Shared::Project(id), contact)], "Morgan");
        assert!(
            state
                .saved_names(&store, Some(Uuid::from_u128(9)))
                .is_empty()
        );
        let next = Circle::new(&account)
            .expect("replacement")
            .identity
            .public();
        state
            .circle
            .trust
            .accept(&account, &next, true)
            .expect("accepted");
        assert!(state.saved_names(&store, Some(id)).is_empty());
    }

    #[test]
    fn a_space_waits_for_its_last_unreadable_row_before_retiring() {
        let mut held = project();
        let project = ("project", Uuid::from_u128(3));
        let task = ("work", Uuid::from_u128(4));
        held.records.insert(project, live_record());
        held.records.insert(task, live_record());
        held.records.get_mut(&task).expect("task").usable = false;
        held.records.get_mut(&project).expect("moved").kid = None;
        assert!(held.has_live_records());
        held.records.get_mut(&task).expect("removed").kid = None;
        assert!(!held.has_live_records());
    }

    #[test]
    fn a_shared_project_needs_its_own_row_once_uploads_begin() {
        let account = Uuid::from_u128(5);
        let ring = Ring::new(Keys::generate(&mut crate::random), &[]).expect("keys");
        let circle = Circle::new(&account.to_string()).expect("sharing identity");
        let mut state = State::new(account, ring, 1, circle);
        let mut held = project();
        held.info.role = RoleDto::Viewer;
        let id = held.info.id;
        state.spaces.insert(id, held);
        state.check_targets();
        let held = state.spaces.get_mut(&id).expect("empty space");
        held.records
            .insert(("work", Uuid::from_u128(4)), live_record());
        state.check_targets();
        assert!(!state.spaces.contains_key(&id));
        assert_eq!(state.closed[0].code, "CLOSED");

        // The next complete read can open immediately. Moving the project later
        // keeps a record of the original target.
        state.closed.clear();
        let mut held = project();
        held.info.role = RoleDto::Viewer;
        let key = ("project", Uuid::from_u128(3));
        held.records.insert(key, live_record());
        held.records
            .insert(("work", Uuid::from_u128(4)), live_record());
        state.spaces.insert(id, held);
        state.check_targets();
        let held = state.spaces.get_mut(&id).expect("shared project");
        held.records.get_mut(&key).expect("moved").kid = None;
        state.check_targets();
        assert!(state.spaces.contains_key(&id));
        assert!(state.closed.is_empty());
    }

    #[test]
    fn an_open_group_keeps_its_owner_kind_and_target_when_its_project_moves() {
        let held = project();
        let mut next = held.info.clone();
        next.target.as_mut().expect("project").goal_id = Some(Uuid::from_u128(4));
        assert!(held.continues_as(&next));
        next.owner.id = Uuid::from_u128(5);
        assert!(!held.continues_as(&next));
        let mut next = held.info.clone();
        next.target.as_mut().expect("project").kind = SharedKindDto::Goal;
        assert!(!held.continues_as(&next));
        let mut next = held.info.clone();
        next.target.as_mut().expect("project").id = Uuid::from_u128(6);
        assert!(!held.continues_as(&next));
    }

    #[test]
    fn a_direct_invitation_waits_for_the_target_in_its_own_space() {
        let mut held = project();
        let key = ("project", Uuid::from_u128(3));
        assert!(held.ready_to_invite(&key, true));
        held.info.members.push(SpaceMemberDto {
            person: PersonDto {
                id: Uuid::from_u128(4),
                name: "Reader".to_owned(),
                username: None,
            },
            role: RoleDto::Viewer,
            joined: false,
            inherited: false,
        });
        assert!(!held.ready_to_invite(&key, false));
        held.records.insert(key, live_record());
        assert!(!held.ready_to_invite(&key, true));
        assert!(held.ready_to_invite(&key, false));
        held.records.get_mut(&key).expect("target").usable = false;
        assert!(!held.ready_to_invite(&key, false));
    }

    #[test]
    fn only_a_known_active_private_record_is_scheduled_for_repair() {
        let account = Uuid::now_v7();
        let key = ("work", Uuid::now_v7());
        let absent = SealedRecordDto {
            cached_history: None,
            kind: key.0.to_owned(),
            id: key.1,
            seq: 2,
            version: 2,
            content: None,
            removal: None,
            file_id: None,
        };
        let space = SpaceDto {
            id: account,
            history: Uuid::now_v7(),
            previous_history: None,
            restore_seq: 0,
            owner: PersonDto {
                id: account,
                name: "Owner".to_owned(),
                username: None,
            },
            target: None,
            role: RoleDto::Owner,
            seq: 2,
            members: Vec::new(),
        };
        let mut held = Held::new(space, None);
        let live = || Kept {
            version: 1,
            kid: Some("current".to_owned()),
            removal_kid: None,
            usable: true,
        };
        held.records.insert(key, live());
        let repair = held
            .unverified_removal(key, &absent, false)
            .expect("repair");
        assert_eq!(
            (repair.space, repair.key, repair.version),
            (account, key, 2)
        );
        assert!(held.live(&key).is_some_and(|kept| kept.usable));
        assert!(held.copy == Copy::Dropped);

        held.records.insert(key, live());
        assert!(held.unverified_removal(key, &absent, true).is_none());
        assert!(held.live(&key).is_none());
        assert_eq!(held.records[&key].version, 2);

        held.info.id = Uuid::now_v7();
        held.info.target = Some(SpaceTargetDto {
            kind: SharedKindDto::Project,
            id: Uuid::now_v7(),
            goal_id: None,
        });
        held.records.insert(key, live());
        assert!(held.unverified_removal(key, &absent, false).is_none());
        assert!(held.live(&key).is_some_and(|kept| !kept.usable));
    }
}
