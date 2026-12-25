//! Encrypted records. The server cannot read them: it knows which space a record is in, its kind,
//! ID and version, and nothing else. A space is everything that one key opens. Each encrypted
//! account has one, and each goal or project it shares has another ([ADR-006]).
//!
//! [ADR-006]: ../../../../docs/adr/006-end-to-end-encryption.md

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::str::FromStr;
use std::sync::Arc;

use async_trait::async_trait;
use jiff::Timestamp;
use uuid::Uuid;

use crate::domains::sharing::limit::InviteLimit;
use crate::domains::sharing::{MAX_INVITED_AS, MAX_MEMBERS, found, grantable, open};
use crate::{DomainError, DomainResult, NewMember, Role, Shared};

#[cfg(test)]
mod tests;

/// Another device changed a record first, or the caller's role changed.
pub const SEALED_CONFLICT: &str = "SEALED_CONFLICT";
pub const SEALED_HISTORY_CHANGED: &str = "SEALED_HISTORY_CHANGED";
/// The account is encrypted, so the routes that read or write plaintext are closed to it.
pub const ACCOUNT_ENCRYPTED: &str = "ACCOUNT_ENCRYPTED";
/// The account is not encrypted.
pub const ACCOUNT_NOT_ENCRYPTED: &str = "ACCOUNT_NOT_ENCRYPTED";

/// HTTP conflicts. A changed history requires a fresh decision, never an automatic retry.
/// The last three are RSAuth's.
pub const CONFLICTS: [&str; 7] = [
    SEALED_CONFLICT,
    SEALED_HISTORY_CHANGED,
    ACCOUNT_ENCRYPTED,
    ACCOUNT_NOT_ENCRYPTED,
    "ENCRYPTION_REQUIRED",
    "ENCRYPTION_KEY_REPLACED",
    "ENCRYPTION_OFF",
];

/// Most records on the ordinary changes route. Larger edits take the backup restore route.
pub const MAX_CHANGES: usize = 1000;
/// Largest JSON request for an atomic edit, a backup restore or a change of encryption.
pub const MAX_SEALED_BODY: usize = 128 * 1024 * 1024;
/// Longest sealed record, in characters of base64url.
pub const MAX_SEALED: usize = 2 * 1024 * 1024;
/// Enough for a 160-character title in UTF-8, sealed and encoded as base64url.
pub const MAX_INVITATION_TITLE: usize = 960;
/// Characters of a key ID: 16 bytes in base64url.
const KID: usize = 22;

macro_rules! kinds {
    ($($kind:ident = $name:literal,)+) => {
        /// What a record is, which the server uses to decide what an editor may change.
        #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub enum RecordKind {
            $($kind,)+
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

    /// Whether an editor may make this change. The server cannot see what is in a record, so an
    /// editor's device is what keeps the title of a project as it is.
    fn editable(self, change: Action) -> bool {
        match self {
            Self::Work
            | Self::LabelAssignment
            | Self::Attachment
            | Self::Comment
            | Self::StatusUpdate
            | Self::Activity => true,
            // Task progress advances the project revision and leaves the goal unchanged.
            Self::Project => change == Action::Update,
            // Deleting a task deletes its dependencies.
            Self::Dependency => change == Action::Delete,
            Self::Goal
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
    /// `None` when the record was removed from the space.
    pub content: Option<Sealed>,
    /// Historical removals lack an envelope.
    pub removal: Option<Sealed>,
    /// The file of an attachment.
    pub file: Option<Uuid>,
}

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
    /// A live record or a sealed removal, never both.
    pub content: Option<Sealed>,
    pub removal: Option<Sealed>,
    pub file: Option<Uuid>,
}

impl SealedChange {
    fn action(&self) -> Action {
        match (&self.content, self.version) {
            (None, _) => Action::Delete,
            (Some(_), 1) => Action::Create,
            (Some(_), _) => Action::Update,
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

#[async_trait]
pub trait SealedRepository: Send + Sync {
    async fn is_encrypted(&self, account: Uuid) -> DomainResult<bool>;

    /// The spaces the account can open, through its own membership or the goal's.
    async fn spaces(&self, account: Uuid) -> DomainResult<Vec<Space>>;

    /// Everyone with a membership of these spaces, oldest first.
    async fn members(&self, spaces: &[Uuid]) -> DomainResult<Vec<SpaceMember>>;

    /// Accounts with access to at least one of the caller's spaces.
    async fn visible_names(&self, caller: Uuid, accounts: &[Uuid]) -> DomainResult<Vec<Uuid>>;

    async fn invitations(&self, account: Uuid) -> DomainResult<Vec<SpaceInvitation>>;

    /// In order of `seq`, after `after`.
    async fn records(&self, space: Uuid, after: i64, limit: u32)
    -> DomainResult<Vec<SealedRecord>>;

    /// All of it or nothing. `false` when a version is not the next one, or when `spaces` no
    /// longer describes what the account may do.
    async fn push(
        &self,
        account: Uuid,
        spaces: &[Space],
        changes: &[SealedChange],
    ) -> DomainResult<bool>;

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
        caller: Option<ObservedAccount>,
        space: Uuid,
        id: Uuid,
        file: SealedFile,
        plain: bool,
    ) -> DomainResult<()>;

    /// A file that a record in one of the account's spaces names.
    async fn file(&self, account: Uuid, id: Uuid) -> DomainResult<Option<SealedFile>>;
}

pub struct SealedService {
    repository: Arc<dyn SealedRepository>,
    lookups: InviteLimit,
    sends: InviteLimit,
}

fn missing(space: Uuid) -> DomainError {
    DomainError::not_found("Space", space.to_string())
}

fn conflict() -> DomainError {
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
        }
    }

    pub async fn visible_names(&self, caller: Uuid, accounts: &[Uuid]) -> DomainResult<Vec<Uuid>> {
        self.require_encrypted(caller).await?;
        self.repository.visible_names(caller, accounts).await
    }

    pub async fn is_encrypted(&self, account: Uuid) -> DomainResult<bool> {
        self.repository.is_encrypted(account).await
    }

    /// Everything else here is only for encrypted accounts.
    pub async fn require_encrypted(&self, account: Uuid) -> DomainResult<()> {
        if self.is_encrypted(account).await? {
            return Ok(());
        }
        Err(DomainError::business_rule(
            "Encryption is off for this account.",
            ACCOUNT_NOT_ENCRYPTED,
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
        space: Uuid,
        after: i64,
        limit: u32,
    ) -> DomainResult<Vec<SealedRecord>> {
        self.space(account, space, Role::Viewer).await?;
        self.repository.records(space, after, limit).await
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
        let mut known: HashMap<Uuid, Space> = self
            .spaces(account)
            .await?
            .into_iter()
            .map(|space| (space.id, space))
            .collect();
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
            if change.content.is_some() == change.removal.is_some() {
                return Err(DomainError::validation(
                    "Send either the sealed record or its sealed removal.",
                )
                .with_field("changes"));
            }
            if change.file.is_some()
                != (change.kind == RecordKind::Attachment && change.content.is_some())
            {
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
                && change.kind.requires_position(change.content.is_none())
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
    ) -> DomainResult<()> {
        if self.repository.push(account, spaces, changes).await? {
            Ok(())
        } else {
            Err(conflict())
        }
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
        self.lookups.count(account, Timestamp::now())
    }

    /// Count direct sends even when the caller already knows the account ID. A normal
    /// lookup and send use separate counters so they consume one invitation each.
    pub async fn invite(
        &self,
        owner: ObservedAccount,
        space: Uuid,
        member: NewMember,
        title: Option<Sealed>,
    ) -> DomainResult<()> {
        self.sends.count(owner.id, Timestamp::now())?;
        if title
            .as_ref()
            .is_some_and(|title| title.data.len() > MAX_INVITATION_TITLE)
        {
            return Err(
                DomainError::validation("The encrypted title is too long.").with_field("title")
            );
        }
        let space = self.space(owner.id, space, Role::Owner).await?;
        grantable(member.role)?;
        let length = member.invited_as.chars().count();
        if length == 0 || length > MAX_INVITED_AS {
            return Err(
                DomainError::validation("Enter a username or an email address.")
                    .with_field("account"),
            );
        }
        if member.account == owner.id {
            return Err(DomainError::validation("This is your own account.").with_field("account"));
        }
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
        if !self.is_encrypted(member.account).await? {
            return Err(DomainError::business_rule(
                "This person has not turned on encryption, so they could not open it.",
                "MEMBER_NOT_ENCRYPTED",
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
        caller: Option<ObservedAccount>,
        space: Uuid,
        id: Uuid,
        file: SealedFile,
        plain: bool,
    ) -> DomainResult<()> {
        self.repository
            .add_file(caller, space, id, file, plain)
            .await
    }

    pub async fn file(&self, account: Uuid, id: Uuid) -> DomainResult<SealedFile> {
        self.repository
            .file(account, id)
            .await?
            .ok_or_else(|| DomainError::not_found("File", id.to_string()))
    }
}
