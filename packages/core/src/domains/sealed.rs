//! Encrypted records. The server cannot read them: it knows which space a record is in, its kind,
//! ID and version, and nothing else. A space is everything that one key opens. Each encrypted
//! account has one, and each goal or project it shares has another ([ADR-006]).
//!
//! [ADR-006]: ../../../../docs/adr/006-end-to-end-encryption.md

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::net::IpAddr;
use std::str::FromStr;
use std::sync::Arc;

use async_trait::async_trait;
use uuid::Uuid;

use crate::domains::sharing::limit::InviteLimit;
use crate::domains::sharing::{MAX_INVITED_AS, MAX_MEMBERS, found, grantable, open};
use crate::{DomainError, DomainResult, MAX_BACKUP_ROWS, NewMember, Role, Shared};

#[cfg(test)]
mod tests;

/// Transport metadata for a device archive restore. The authenticated account is passed separately.
#[derive(Clone, Copy)]
pub struct BackupAudit {
    pub peer: Option<IpAddr>,
}

/// Another device changed a record first, or the caller's role changed.
pub const SEALED_CONFLICT: &str = "SEALED_CONFLICT";
pub const SEALED_HISTORY_CHANGED: &str = "SEALED_HISTORY_CHANGED";
/// No app data space exists yet. The device must initialize the account vault.
pub const VAULT_MISSING: &str = "VAULT_MISSING";

pub struct BackupMerge {
    pub transfer: Option<BackupTransfer>,
    pub audit: BackupAudit,
}

pub struct SpaceChanges {
    pub account_history: Uuid,
    pub placed: Vec<(SpaceScope, Uuid)>,
    pub ended: Vec<(Uuid, Uuid, i64)>,
    pub invited: Vec<(Uuid, NewMember, Option<Sealed>)>,
    pub removed: Vec<(Uuid, Uuid)>,
}

impl SpaceChanges {
    pub fn check(&self, account: Uuid, changes: &[SealedChange], groups: bool) -> DomainResult<()> {
        let invalid = || {
            DomainError::validation("Send distinct spaces and people for this sharing change.")
                .with_field("sharing")
        };
        if self.account_history.is_nil()
            || self.placed.len() + self.ended.len() > 2000
            || self.invited.len() + self.removed.len() > 100
            || (!groups
                && self.placed.is_empty()
                && self.ended.is_empty()
                && self.invited.is_empty()
                && self.removed.is_empty())
        {
            return Err(invalid());
        }
        let mut spaces = HashSet::new();
        for (scope, history) in &self.placed {
            let Some(target) = scope.shared() else {
                return Err(invalid());
            };
            if target.id() == account || history.is_nil() || !spaces.insert(target.id()) {
                return Err(invalid());
            }
        }
        let written: HashSet<_> = changes.iter().map(|change| change.space).collect();
        for (id, history, seq) in &self.ended {
            if *id == account
                || history.is_nil()
                || *seq < 0
                || !spaces.insert(*id)
                || written.contains(id)
            {
                return Err(invalid());
            }
        }
        let mut people = HashSet::new();
        for (space, person) in self
            .invited
            .iter()
            .map(|(space, member, _)| (*space, member.account))
            .chain(self.removed.iter().copied())
        {
            if space == account || person == account || !people.insert((space, person)) {
                return Err(invalid());
            }
        }
        Ok(())
    }
}

/// HTTP conflicts. A changed history requires a fresh decision.
pub const CONFLICTS: [&str; 5] = [
    SEALED_CONFLICT,
    SEALED_HISTORY_CHANGED,
    VAULT_MISSING,
    "ENCRYPTION_REQUIRED",
    "ENCRYPTION_KEY_REPLACED",
];

/// Most records on the ordinary changes route. Larger edits take the backup restore route.
pub const MAX_CHANGES: usize = 1000;

/// The largest list of positions accepted by the records reader.
pub const MAX_RECORD_READ_SPACES: usize = 1000;
/// The largest number of rows returned across a whole batch.
const MAX_RECORD_READ_ROWS: u32 = 1000;

/// Largest JSON request for an atomic edit, a backup restore or a change of encryption.
pub const MAX_SEALED_BODY: usize = 128 * 1024 * 1024;
/// Longest sealed record, in characters of base64url.
pub const MAX_SEALED: usize = 2 * 1024 * 1024;
/// Enough for a 160-character title in UTF-8, sealed and encoded as base64url.
pub const MAX_INVITATION_TITLE: usize = 960;
/// Characters of a key ID: 16 bytes in base64url.
const KID: usize = 22;

macro_rules! kinds {
    ($($(#[$note:meta])* $kind:ident = $name:literal,)+) => {
        /// What a record is, which the server uses to decide what an editor may change.
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub enum RecordKind {
            $($(#[$note])* $kind,)+
        }

        impl RecordKind {
            pub fn as_str(self) -> &'static str {
                match self {
                    $(Self::$kind => $name,)+
                }
            }
        }

        impl FromStr for RecordKind {
            type Err = String;

            fn from_str(value: &str) -> Result<Self, Self::Err> {
                match value {
                    $($name => Ok(Self::$kind),)+
                    other => Err(other.to_owned()),
                }
            }
        }
    };
}

kinds! {
    Goal = "goal",
    Project = "project",
    /// The part of a project that changes with its tasks.
    Progress = "progress",
    Work = "work",
    WorkLinks = "work_links",
    Field = "field",
    View = "view",
    Label = "label",
    LabelAssignment = "label_assignment",
    Dependency = "dependency",
    Attachment = "attachment",
    Comment = "comment",
    StatusUpdate = "status_update",
    Activity = "activity",
    Chat = "chat",
    Inbox = "inbox",
}

impl fmt::Display for RecordKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl RecordKind {
    /// A separate record can arrive after its task has left, or the task can
    /// leave before the owner has read a new comment, file or label.
    pub fn requires_position(self, removing: bool) -> bool {
        match self {
            Self::Comment | Self::Attachment | Self::LabelAssignment => !removing,
            Self::Work => removing,
            _ => false,
        }
    }

    /// Whether an editor may make this change. The server cannot see what is in a record, so what
    /// only the owner decides is in records that only the owner writes.
    fn editable(self, change: Action) -> bool {
        match self {
            Self::Work
            | Self::LabelAssignment
            | Self::Attachment
            | Self::Comment
            | Self::StatusUpdate
            | Self::Activity => true,
            // Every change of a task advances its project.
            Self::Progress => change == Action::Update,
            // Deleting a task deletes its dependencies.
            Self::Dependency => change == Action::Delete,
            Self::Goal
            | Self::Project
            | Self::Field
            | Self::View
            | Self::Label
            | Self::Chat
            | Self::Inbox
            | Self::WorkLinks => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Action {
    Create,
    Update,
    Delete,
}

/// What one key opens.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SpaceScope {
    /// Everything the owner does not share. Its key is the one of the account.
    Account,
    /// A shared goal without its projects.
    Goal(Uuid),
    /// A shared project, or a project of a shared goal.
    Project { id: Uuid, goal: Option<Uuid> },
}

impl SpaceScope {
    pub fn shared(self) -> Option<Shared> {
        match self {
            Self::Account => None,
            Self::Goal(id) => Some(Shared::Goal(id)),
            Self::Project { id, .. } => Some(Shared::Project(id)),
        }
    }
}

/// A space as one account sees it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Space {
    /// The account for its own space, otherwise the RSAuth group that has the key.
    pub id: Uuid,
    pub owner: Uuid,
    pub scope: SpaceScope,
    pub role: Role,
    /// Only positions in the same history are directly comparable.
    pub history: Uuid,
    pub previous_history: Option<Uuid>,
    pub restore_seq: i64,
    /// The position of the newest change.
    pub seq: i64,
}

/// The committed record position in one space's history.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SpacePosition {
    pub id: Uuid,
    pub history: Uuid,
    pub seq: i64,
}

/// The private space and settled audience used to prepare a new inherited project group.
pub struct ProjectPublication {
    pub account: Space,
    pub goal: Space,
    pub project: Space,
    pub members: Vec<(Uuid, Role)>,
    pub kid: String,
}

/// An account in the space of a goal or project.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SpaceMember {
    pub space: Uuid,
    pub account: Uuid,
    pub role: Role,
    /// What the owner typed, while the invitation is open.
    pub invited_as: Option<String>,
    /// In the shared goal of this project.
    pub inherited: bool,
}

/// A pending invitation has at most a separately sealed title.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SpaceInvitation {
    pub space: Space,
    pub title: Option<Sealed>,
}

/// Ciphertext and the ID of the key that opens it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Sealed {
    pub kid: String,
    pub data: String,
}

impl Sealed {
    pub fn new(kid: String, data: String) -> DomainResult<Self> {
        let encoded = |text: &str| {
            text.bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        };
        if kid.len() != KID || !encoded(&kid) {
            return Err(DomainError::validation("Send the ID of the key.").with_field("kid"));
        }
        if data.is_empty() || !encoded(&data) {
            return Err(
                DomainError::validation("Send an encrypted record in base64url.")
                    .with_field("sealed"),
            );
        }
        if data.len() > MAX_SEALED {
            return Err(DomainError::validation("This record is too large.").with_field("sealed"));
        }
        Ok(Self { kid, data })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SealedRecord {
    pub kind: RecordKind,
    pub id: Uuid,
    /// Counts up from 1. It is sealed into the content, so an older copy does not open as a newer
    /// one.
    pub version: i64,
    pub seq: i64,
    /// The record, or the proof that a device removed it from the space.
    pub content: Sealed,
    pub removed: bool,
    /// The file of an attachment.
    pub file: Option<Uuid>,
}

/// One page's records, grouped in request order by space ID.
pub type SpaceRecords = Vec<(Uuid, Vec<SealedRecord>)>;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SealedChange {
    pub space: Uuid,
    /// Last position read before a shared task or one of its related records changed.
    pub expected_seq: Option<i64>,
    /// Absent only while creating an account's first encrypted space from plaintext.
    pub history: Option<Uuid>,
    pub kind: RecordKind,
    pub id: Uuid,
    /// One more than the version it replaces.
    pub version: i64,
    /// The record, or the proof that a device removed it from the space.
    pub content: Sealed,
    pub removed: bool,
    pub file: Option<Uuid>,
}

impl SealedChange {
    fn action(&self) -> Action {
        match (self.removed, self.version) {
            (true, _) => Action::Delete,
            (false, 1) => Action::Create,
            (false, _) => Action::Update,
        }
    }
}

/// The caller and the private history seen by this device. A server restore rotates
/// all spaces, including the private space of someone answering an invitation.
#[derive(Clone, Copy, Debug)]
pub struct ObservedAccount {
    pub id: Uuid,
    pub history: Uuid,
}

/// A sealed file: whose storage it counts against, and its size.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SealedFile {
    pub owner: Uuid,
    pub size: i64,
}

/// Identity conditions for a reviewed cross-account encrypted merge.
pub struct BackupTransfer {
    pub sources: Vec<Uuid>,
    pub destinations: Vec<Uuid>,
}

#[derive(Debug, Eq, PartialEq)]
pub struct BackupReplacement {
    pub owned_revision: i64,
    pub spaces: Vec<(Uuid, Uuid, i64)>,
}

impl BackupReplacement {
    pub fn check(&self, account: Uuid) -> DomainResult<()> {
        if self.owned_revision < 0
            || self.spaces.len() > MAX_BACKUP_ROWS
            || self.spaces.windows(2).any(|pair| pair[0].0 >= pair[1].0)
            || self
                .spaces
                .iter()
                .any(|(id, history, seq)| id.is_nil() || history.is_nil() || *seq < 0)
            || self
                .spaces
                .binary_search_by_key(&account, |position| position.0)
                .is_err()
        {
            return Err(DomainError::validation(
                "Use the positions of a reviewed backup replacement.",
            )
            .with_field("replacement"));
        }
        Ok(())
    }
}

pub fn replacement_conflict() -> DomainError {
    DomainError::business_rule(
        "Your planning data or sharing changed. Preview the backup again.",
        "BACKUP_REPLACE_CONFLICT",
    )
}

impl BackupTransfer {
    pub fn checked(sources: Vec<Uuid>, destinations: Vec<Uuid>) -> DomainResult<Self> {
        let valid = |ids: &[Uuid]| ids.windows(2).all(|pair| pair[0] < pair[1]);
        if sources.is_empty()
            || sources.len() > destinations.len()
            || destinations.len() > MAX_BACKUP_ROWS
            || !valid(&sources)
            || !valid(&destinations)
            || sources
                .iter()
                .any(|id| destinations.binary_search(id).is_ok())
        {
            return Err(
                DomainError::validation("Use the IDs of a reviewed backup transfer.")
                    .with_field("transfer"),
            );
        }
        Ok(Self {
            sources,
            destinations,
        })
    }
}

pub fn backup_conflict() -> DomainError {
    DomainError::business_rule(
        "The backup overlaps existing records or the available IDs changed. Preview the backup again.",
        "BACKUP_CONFLICT",
    )
}

#[async_trait]
pub trait SealedRepository: Send + Sync {
    async fn is_initialized(&self, account: Uuid) -> DomainResult<bool>;

    /// The spaces the account can open, through its own membership or the goal's.
    async fn spaces(&self, account: Uuid) -> DomainResult<Vec<Space>>;

    /// Everyone with a membership of these spaces, oldest first.
    async fn members(&self, spaces: &[Uuid]) -> DomainResult<Vec<SpaceMember>>;

    /// Accounts with access to at least one of the caller's spaces.
    async fn visible_names(&self, caller: Uuid, accounts: &[Uuid]) -> DomainResult<Vec<Uuid>>;

    /// Only requested record IDs reserved outside the caller's account.
    async fn backup_collisions(&self, account: Uuid, ids: &[Uuid]) -> DomainResult<Vec<Uuid>>;

    async fn backup_position(&self, account: Uuid) -> DomainResult<BackupReplacement>;

    async fn replace_backup(
        &self,
        account: Uuid,
        replacement: &BackupReplacement,
        changes: &[SealedChange],
        audit: BackupAudit,
    ) -> DomainResult<()>;

    async fn invitations(&self, account: Uuid) -> DomainResult<Vec<SpaceInvitation>>;

    /// In request order by space, then by position, after each requested position.
    async fn records(&self, asked: &[(Uuid, i64)], limit: u32) -> DomainResult<SpaceRecords>;

    /// The positions after an atomic write. `None` when a version is not the next one, or when `spaces` no
    /// longer describes what the account may do.
    async fn push(
        &self,
        account: Uuid,
        spaces: &[Space],
        changes: &[SealedChange],
        transfer: Option<&BackupTransfer>,
        audit: Option<BackupAudit>,
    ) -> DomainResult<Option<Vec<SpacePosition>>>;

    /// Adds a space for a goal or project, or moves a project's space to another goal. `false`
    /// when the ID or the goal or project has a different space already.
    async fn save_space(
        &self,
        owner: ObservedAccount,
        id: Uuid,
        scope: SpaceScope,
    ) -> DomainResult<Option<Uuid>>;

    /// `false` while it still has records.
    async fn delete_space(&self, owner: ObservedAccount, id: Uuid) -> DomainResult<bool>;

    /// `false` when the account is in the space already.
    async fn invite(
        &self,
        owner: ObservedAccount,
        space: &Space,
        member: &NewMember,
        title: Option<&Sealed>,
    ) -> DomainResult<bool>;

    async fn set_role(
        &self,
        owner: ObservedAccount,
        space: &Space,
        account: Uuid,
        role: Role,
    ) -> DomainResult<bool>;

    async fn remove_member(
        &self,
        caller: ObservedAccount,
        space: &Space,
        account: Uuid,
    ) -> DomainResult<bool>;

    async fn accept(&self, account: ObservedAccount, space: Uuid) -> DomainResult<bool>;

    async fn decline(&self, account: ObservedAccount, space: Uuid) -> DomainResult<bool>;

    /// Only a private upload before first enable has no observed account.
    async fn add_file(
        &self,
        caller: ObservedAccount,
        space: Uuid,
        id: Uuid,
        file: SealedFile,
    ) -> DomainResult<()>;

    /// A file that a record in one of the account's spaces names.
    async fn file(&self, account: Uuid, id: Uuid) -> DomainResult<Option<SealedFile>>;
}

pub struct SealedService {
    repository: Arc<dyn SealedRepository>,
    lookups: InviteLimit,
    sends: InviteLimit,
    backup_lookups: InviteLimit,
}

fn missing(space: Uuid) -> DomainError {
    DomainError::not_found("Space", space.to_string())
}

pub fn conflict() -> DomainError {
    DomainError::business_rule(
        "Another device changed this first. Load the changes and try again.",
        SEALED_CONFLICT,
    )
}

pub fn history_changed() -> DomainError {
    DomainError::business_rule(
        "The server history changed. Reload and check the restored records before trying again.",
        SEALED_HISTORY_CHANGED,
    )
}

impl SealedService {
    pub fn new(repository: Arc<dyn SealedRepository>) -> Self {
        Self {
            repository,
            lookups: InviteLimit::default(),
            sends: InviteLimit::default(),
            backup_lookups: InviteLimit::default(),
        }
    }

    pub async fn visible_names(&self, caller: Uuid, accounts: &[Uuid]) -> DomainResult<Vec<Uuid>> {
        self.require_initialized(caller).await?;
        self.repository.visible_names(caller, accounts).await
    }

    pub fn count_backup_lookup(&self, account: Uuid) -> DomainResult<()> {
        self.backup_lookups
            .count(account, crate::clock::now())
            .map_err(|error| {
                DomainError::business_rule(
                    "You have checked several backups. Try again in a few minutes.",
                    "BACKUP_LOOKUP_RATE_LIMITED",
                )
                .with_context("retryAfterSecs", error.context()["retryAfterSecs"].clone())
            })
    }

    pub async fn backup_collisions(&self, account: Uuid, ids: &[Uuid]) -> DomainResult<Vec<Uuid>> {
        if ids.is_empty()
            || ids.len() > MAX_BACKUP_ROWS
            || ids.windows(2).any(|pair| pair[0] >= pair[1])
        {
            return Err(
                DomainError::validation("Send up to 100,000 distinct, sorted backup IDs.")
                    .with_field("ids"),
            );
        }
        self.require_initialized(account).await?;
        self.count_backup_lookup(account)?;
        self.repository.backup_collisions(account, ids).await
    }

    pub async fn backup_position(&self, account: Uuid) -> DomainResult<BackupReplacement> {
        self.require_initialized(account).await?;
        self.repository.backup_position(account).await
    }

    pub async fn replace_backup(
        &self,
        account: Uuid,
        replacement: &BackupReplacement,
        changes: &[SealedChange],
        audit: BackupAudit,
    ) -> DomainResult<()> {
        replacement.check(account)?;
        let (_, history, _) = replacement
            .spaces
            .iter()
            .find(|space| space.0 == account)
            .ok_or_else(replacement_conflict)?;
        if changes
            .iter()
            .any(|change| change.space != account || change.history != Some(*history))
        {
            return Err(DomainError::validation(
                "Seal a new private snapshot under the current key.",
            )
            .with_field("changes"));
        }
        self.repository
            .replace_backup(account, replacement, changes, audit)
            .await
    }

    pub async fn is_initialized(&self, account: Uuid) -> DomainResult<bool> {
        self.repository.is_initialized(account).await
    }

    /// Sync and sharing require a registered account vault.
    pub async fn require_initialized(&self, account: Uuid) -> DomainResult<()> {
        if self.is_initialized(account).await? {
            return Ok(());
        }
        Err(DomainError::business_rule(
            "Finish setting up this account on a signed-in device.",
            VAULT_MISSING,
        ))
    }

    pub async fn spaces(&self, account: Uuid) -> DomainResult<Vec<Space>> {
        self.repository.spaces(account).await
    }

    /// Without access a space does not exist, and a role that is too low is refused.
    pub async fn space(&self, account: Uuid, id: Uuid, needed: Role) -> DomainResult<Space> {
        let space = self
            .spaces(account)
            .await?
            .into_iter()
            .find(|space| space.id == id)
            .ok_or_else(|| missing(id))?;
        if space.role < needed {
            return Err(DomainError::forbidden(match needed {
                Role::Owner => "Only the owner can do this.",
                _ => "You can only view this.",
            }));
        }
        Ok(space)
    }

    /// The people in `spaces`. Only the owner sees open invitations.
    pub async fn members(&self, spaces: &[Space]) -> DomainResult<Vec<SpaceMember>> {
        let owned: HashSet<Uuid> = spaces
            .iter()
            .filter(|space| space.role == Role::Owner)
            .map(|space| space.id)
            .collect();
        let ids: Vec<Uuid> = spaces.iter().map(|space| space.id).collect();
        let mut members = self.repository.members(&ids).await?;
        members.retain(|member| member.invited_as.is_none() || owned.contains(&member.space));
        Ok(members)
    }

    pub async fn invitations(&self, account: Uuid) -> DomainResult<Vec<SpaceInvitation>> {
        self.repository.invitations(account).await
    }

    pub async fn records(
        &self,
        account: Uuid,
        asked: &[(Uuid, i64)],
        owned: bool,
    ) -> DomainResult<SpaceRecords> {
        if asked.is_empty() || asked.len() > MAX_RECORD_READ_SPACES {
            return Err(DomainError::validation(format!(
                "Ask for between 1 and {MAX_RECORD_READ_SPACES} spaces."
            ))
            .with_field("spaces"));
        }
        let mut seen = HashSet::new();
        if asked
            .iter()
            .any(|&(id, after)| after < 0 || !seen.insert(id))
        {
            return Err(DomainError::validation(
                "Ask for each space once and use positions of zero or higher.",
            )
            .with_field("spaces"));
        }
        let allowed: HashSet<_> = self
            .spaces(account)
            .await?
            .into_iter()
            .filter(|space| !owned || space.owner == account)
            .map(|space| space.id)
            .collect();
        let asked: Vec<_> = asked
            .iter()
            .copied()
            .filter(|(id, _)| allowed.contains(id))
            .collect();
        if asked.is_empty() {
            return Ok(Vec::new());
        }
        self.repository.records(&asked, MAX_RECORD_READ_ROWS).await
    }

    /// Checks what the account may do and returns the spaces that `changes` touch, so that the
    /// caller can check the keys before [`SealedService::push`].
    pub async fn check(&self, account: Uuid, changes: &[SealedChange]) -> DomainResult<Vec<Space>> {
        if changes.is_empty() || changes.len() > MAX_CHANGES {
            return Err(DomainError::validation(format!(
                "Send between 1 and {MAX_CHANGES} changes."
            ))
            .with_field("changes"));
        }
        self.check_restored(account, changes).await
    }

    /// Like [`SealedService::check`], for as many changes as a restored backup makes.
    pub async fn check_restored(
        &self,
        account: Uuid,
        changes: &[SealedChange],
    ) -> DomainResult<Vec<Space>> {
        Self::check_spaces(account, changes, self.spaces(account).await?)
    }

    /// Check a batch including a new space to be published in the same transaction.
    pub fn check_spaces(
        account: Uuid,
        changes: &[SealedChange],
        spaces: Vec<Space>,
    ) -> DomainResult<Vec<Space>> {
        let mut known: HashMap<Uuid, Space> =
            spaces.into_iter().map(|space| (space.id, space)).collect();
        let mut seen = HashSet::new();
        for change in changes {
            let space = known
                .get(&change.space)
                .ok_or_else(|| missing(change.space))?;
            if change.kind == RecordKind::WorkLinks && space.id != account {
                return Err(DomainError::forbidden(
                    "App links belong in your own space.",
                ));
            }
            if !seen.insert((change.space, change.kind, change.id)) || change.version < 1 {
                return Err(DomainError::validation(
                    "Send each record once, with its next version.",
                )
                .with_field("changes"));
            }
            if change.file.is_some() != (change.kind == RecordKind::Attachment && !change.removed) {
                return Err(
                    DomainError::validation("Name the file of each attachment.").with_field("file")
                );
            }
            let allowed = match space.role {
                Role::Owner => true,
                Role::Editor => change.kind.editable(change.action()),
                Role::Viewer => false,
            };
            if !allowed {
                return Err(DomainError::forbidden(match space.role {
                    Role::Viewer => "You can only view this.",
                    _ => "Only the owner can do this.",
                }));
            }
            if change.history != Some(space.history) {
                return Err(history_changed());
            }
            if space.scope != SpaceScope::Account
                && change.kind.requires_position(change.removed)
                && change.expected_seq != Some(space.seq)
            {
                return Err(conflict());
            }
        }
        let touched: HashSet<Uuid> = changes.iter().map(|change| change.space).collect();
        known.retain(|id, _| touched.contains(id));
        Ok(known.into_values().collect())
    }

    /// Call it with what [`SealedService::check`] returned for the same changes.
    pub async fn push(
        &self,
        account: Uuid,
        spaces: &[Space],
        changes: &[SealedChange],
    ) -> DomainResult<Vec<SpacePosition>> {
        self.push_transfer(account, spaces, changes, None, None)
            .await
    }

    /// A transfer commits only while the reviewed identities have the same availability.
    pub async fn push_transfer(
        &self,
        account: Uuid,
        spaces: &[Space],
        changes: &[SealedChange],
        transfer: Option<&BackupTransfer>,
        audit: Option<BackupAudit>,
    ) -> DomainResult<Vec<SpacePosition>> {
        self.check_backup_transfer(account, changes, transfer)?;
        self.repository
            .push(account, spaces, changes, transfer, audit)
            .await?
            .ok_or_else(conflict)
    }

    pub fn check_backup_transfer(
        &self,
        account: Uuid,
        changes: &[SealedChange],
        transfer: Option<&BackupTransfer>,
    ) -> DomainResult<()> {
        if let Some(transfer) = transfer {
            let private: HashSet<_> = changes
                .iter()
                .filter(|change| change.space == account)
                .map(|change| change.id)
                .collect();
            if !transfer.destinations.iter().all(|id| private.contains(id)) {
                return Err(DomainError::validation(
                    "Include each imported ID in the private space.",
                )
                .with_field("transfer"));
            }
            self.count_backup_lookup(account)?;
        }
        Ok(())
    }

    pub async fn save_space(
        &self,
        owner: ObservedAccount,
        id: Uuid,
        scope: SpaceScope,
    ) -> DomainResult<Uuid> {
        self.repository
            .save_space(owner, id, scope)
            .await?
            .ok_or_else(conflict)
    }

    /// The records go back to the account's own space first.
    pub async fn delete_space(&self, owner: ObservedAccount, id: Uuid) -> DomainResult<()> {
        let space = self.space(owner.id, id, Role::Owner).await?;
        if space.scope == SpaceScope::Account {
            return Err(missing(id));
        }
        if self.repository.delete_space(owner, id).await? {
            Ok(())
        } else {
            Err(DomainError::business_rule(
                "Move the records out of this space first.",
                "SPACE_NOT_EMPTY",
            ))
        }
    }

    /// Counts a lookup of another account: the answer tells whether it exists.
    pub fn count_lookup(&self, account: Uuid) -> DomainResult<()> {
        self.lookups.count(account, crate::clock::now())
    }

    pub fn check_invitation(
        &self,
        owner: Uuid,
        member: &NewMember,
        title: Option<&Sealed>,
    ) -> DomainResult<()> {
        if title.is_some_and(|title| title.data.len() > MAX_INVITATION_TITLE) {
            return Err(
                DomainError::validation("The encrypted title is too long.").with_field("title")
            );
        }
        grantable(member.role)?;
        let length = member.invited_as.chars().count();
        if length == 0 || length > MAX_INVITED_AS {
            return Err(
                DomainError::validation("Enter a username or an email address.")
                    .with_field("account"),
            );
        }
        if member.account == owner {
            return Err(DomainError::validation("This is your own account.").with_field("account"));
        }
        self.sends.count(owner, crate::clock::now())
    }

    pub async fn invite(
        &self,
        owner: ObservedAccount,
        space: Uuid,
        member: NewMember,
        title: Option<Sealed>,
    ) -> DomainResult<()> {
        self.check_invitation(owner.id, &member, title.as_ref())?;
        let space = self.space(owner.id, space, Role::Owner).await?;
        if space.scope == SpaceScope::Account {
            return Err(missing(space.id));
        }
        let people = self.repository.members(&[space.id]).await?;
        if people.iter().filter(|member| !member.inherited).count() >= MAX_MEMBERS {
            return Err(DomainError::business_rule(
                format!("You can share this with at most {MAX_MEMBERS} people."),
                "TOO_MANY_MEMBERS",
            ));
        }
        if !self.is_initialized(member.account).await? {
            return Err(DomainError::business_rule(
                "This person must sign in before they can open a shared space.",
                "MEMBER_KEY_UNAVAILABLE",
            ));
        }
        if !self
            .repository
            .invite(owner, &space, &member, title.as_ref())
            .await?
        {
            return Err(DomainError::business_rule(
                "This person is a member or invited already.",
                "ALREADY_MEMBER",
            ));
        }
        Ok(())
    }

    pub async fn set_role(
        &self,
        owner: ObservedAccount,
        space: Uuid,
        account: Uuid,
        role: Role,
    ) -> DomainResult<()> {
        let space = self.space(owner.id, space, Role::Owner).await?;
        grantable(role)?;
        found(
            self.repository
                .set_role(owner, &space, account, role)
                .await?,
            account,
        )
    }

    /// The owner removes anyone; a member removes only themselves.
    pub async fn remove_member(
        &self,
        caller: ObservedAccount,
        space: Uuid,
        account: Uuid,
    ) -> DomainResult<()> {
        let space = self.space(caller.id, space, Role::Viewer).await?;
        if caller.id != space.owner && caller.id != account {
            return Err(DomainError::forbidden("Only the owner can do this."));
        }
        found(
            self.repository
                .remove_member(caller, &space, account)
                .await?,
            account,
        )
    }

    pub async fn accept(&self, account: ObservedAccount, space: Uuid) -> DomainResult<()> {
        open(self.repository.accept(account, space).await?, space)
    }

    pub async fn decline(&self, account: ObservedAccount, space: Uuid) -> DomainResult<()> {
        open(self.repository.decline(account, space).await?, space)
    }

    pub async fn add_file(
        &self,
        caller: ObservedAccount,
        space: Uuid,
        id: Uuid,
        file: SealedFile,
    ) -> DomainResult<()> {
        self.repository.add_file(caller, space, id, file).await
    }

    pub async fn file(&self, account: Uuid, id: Uuid) -> DomainResult<SealedFile> {
        self.repository
            .file(account, id)
            .await?
            .ok_or_else(|| DomainError::not_found("File", id.to_string()))
    }
}
