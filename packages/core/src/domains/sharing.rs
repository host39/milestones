//! Sharing goals and projects between accounts. The records stay in the owner's account; this
//! domain decides who else may open them and what they may do.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;
use std::sync::Arc;

use async_trait::async_trait;
use jiff::Timestamp;
use uuid::Uuid;

use crate::domains::sharing::limit::InviteLimit;
use crate::{DomainError, DomainResult};

pub mod limit;

/// Most people a goal or project can be shared with, open invitations included.
pub const MAX_MEMBERS: usize = 50;
/// Longest username or email address an owner types, in characters.
pub const MAX_INVITED_AS: usize = 254;

/// What an account may do, weakest first.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Role {
    /// Reads.
    Viewer,
    /// Also changes tasks and subtasks, and comments.
    Editor,
    /// The account the goal or project belongs to: everything, including who else is in it.
    Owner,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Viewer => "viewer",
            Self::Editor => "editor",
            Self::Owner => "owner",
        }
    }
}

impl fmt::Display for Role {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for Role {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "viewer" => Ok(Self::Viewer),
            "editor" => Ok(Self::Editor),
            "owner" => Ok(Self::Owner),
            other => Err(other.to_owned()),
        }
    }
}

/// What can be shared. A member of a goal is a member of all its projects.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub enum Shared {
    Goal(Uuid),
    Project(Uuid),
}

impl Shared {
    pub fn id(self) -> Uuid {
        match self {
            Self::Goal(id) | Self::Project(id) => id,
        }
    }

    pub fn kind(self) -> &'static str {
        match self {
            Self::Goal(_) => "goal",
            Self::Project(_) => "project",
        }
    }

    fn missing(self) -> DomainError {
        let name = match self {
            Self::Goal(_) => "Goal",
            Self::Project(_) => "Project",
        };
        DomainError::not_found(name, self.id().to_string())
    }
}

/// Who made a request, whose records it reaches, and with which role.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Access {
    pub owner: Uuid,
    pub actor: Uuid,
    pub role: Role,
}

/// A goal or project of someone else that the account can open.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SharedItem {
    pub target: Shared,
    pub owner: Uuid,
    pub role: Role,
}

/// An account in a goal or project.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Member {
    pub account: Uuid,
    pub role: Role,
    /// What the owner typed to invite the account, while the invitation is open: the owner learns
    /// the account's name only once it joins.
    pub invited_as: Option<String>,
    /// In this project through its goal, where the owner changes it.
    pub inherited: bool,
}

/// An account to invite.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NewMember {
    pub account: Uuid,
    pub role: Role,
    pub invited_as: String,
}

/// An open invitation, as the invited account sees it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Invitation {
    pub id: Uuid,
    pub target: Shared,
    pub owner: Uuid,
    pub title: String,
    pub role: Role,
}

#[async_trait]
pub trait ShareRepository: Send + Sync {
    /// The owner and the account's highest role, through the target or its goal. Open invitations
    /// give none.
    async fn role(&self, account: Uuid, target: Shared) -> DomainResult<Option<(Uuid, Role)>>;

    /// The project a task or subtask is in, whoever owns it.
    async fn project_of(&self, work: Uuid) -> DomainResult<Option<Uuid>>;

    /// Everything of others that the account can open: goals, their projects, and projects.
    async fn shared(&self, account: Uuid) -> DomainResult<Vec<SharedItem>>;

    /// Direct grants and invitations, and each accepted grant through the project's goal.
    async fn members(&self, owner: Uuid, target: Shared) -> DomainResult<Vec<Member>>;

    /// Stores an open invitation. `false` when the account is a member already or the target is
    /// gone.
    async fn invite(&self, owner: Uuid, target: Shared, member: &NewMember) -> DomainResult<bool>;

    /// `false` when the account is not a member of the target itself.
    async fn set_role(
        &self,
        owner: Uuid,
        target: Shared,
        account: Uuid,
        role: Role,
    ) -> DomainResult<bool>;

    /// Removes a member or an open invitation, and the member's assignments in projects the
    /// account can no longer open. `false` when the account is not a member of the target itself.
    async fn remove(&self, owner: Uuid, target: Shared, account: Uuid) -> DomainResult<bool>;

    /// The account's open invitations, oldest first.
    async fn invitations(&self, account: Uuid) -> DomainResult<Vec<Invitation>>;

    /// `false` when the account has no such open invitation.
    async fn accept(&self, account: Uuid, invitation: Uuid) -> DomainResult<bool>;

    /// `false` when the account has no such open invitation.
    async fn decline(&self, account: Uuid, invitation: Uuid) -> DomainResult<bool>;
}

pub fn sharing_confirmation_required() -> DomainError {
    DomainError::business_rule(
        "Confirm that this move will give other people access.",
        "SHARING_CONFIRMATION_REQUIRED",
    )
}

/// Display names of accounts the request may already see.
#[async_trait]
pub trait PersonNames: Send + Sync {
    async fn names(&self, accounts: &[Uuid]) -> DomainResult<BTreeMap<Uuid, String>>;
}

pub struct SharingService {
    shares: Arc<dyn ShareRepository>,
    lookups: InviteLimit,
}

impl SharingService {
    pub fn new(shares: Arc<dyn ShareRepository>) -> Self {
        Self {
            shares,
            lookups: InviteLimit::default(),
        }
    }

    /// The one decision about a goal or project. Without access it does not exist, and a role that
    /// is too low is refused.
    pub async fn access(&self, actor: Uuid, target: Shared, needed: Role) -> DomainResult<Access> {
        let (owner, role) = self
            .shares
            .role(actor, target)
            .await?
            .ok_or_else(|| target.missing())?;
        if role < needed {
            return Err(DomainError::forbidden(match needed {
                Role::Owner => format!("Only the owner of the {} can do this.", target.kind()),
                _ => format!("You can only view this {}.", target.kind()),
            }));
        }
        Ok(Access { owner, actor, role })
    }

    /// Access to a task or subtask known only by its ID.
    pub async fn work_access(&self, actor: Uuid, work: Uuid, needed: Role) -> DomainResult<Access> {
        let missing = || DomainError::not_found("Work item", work.to_string());
        let project = self.shares.project_of(work).await?.ok_or_else(missing)?;
        match self.access(actor, Shared::Project(project), needed).await {
            // Do not say that the project exists.
            Err(DomainError::EntityNotFound { .. }) => Err(missing()),
            result => result,
        }
    }

    pub async fn shared(&self, account: Uuid) -> DomainResult<Vec<SharedItem>> {
        self.shares.shared(account).await
    }

    /// Owners manage each grant and invitation. Other people see one effective role per account.
    pub async fn members(&self, caller: Uuid, target: Shared) -> DomainResult<Vec<Member>> {
        let access = self.access(caller, target, Role::Viewer).await?;
        let mut members = vec![Member {
            account: access.owner,
            role: Role::Owner,
            invited_as: None,
            inherited: false,
        }];
        let grants = self.shares.members(access.owner, target).await?;
        if access.role == Role::Owner {
            members.extend(grants);
            return Ok(members);
        }
        for grant in grants
            .into_iter()
            .filter(|grant| grant.invited_as.is_none())
        {
            if let Some(person) = members
                .iter_mut()
                .find(|person| person.account == grant.account)
            {
                if grant.role > person.role || (grant.role == person.role && !grant.inherited) {
                    *person = grant;
                }
            } else {
                members.push(grant);
            }
        }
        Ok(members)
    }

    /// Checks that the caller may invite people. Call it before looking an account up, so only an
    /// owner learns whether an account exists, and only a few times.
    pub async fn check_invite(&self, caller: Uuid, target: Shared) -> DomainResult<()> {
        self.may_invite(caller, target).await?;
        self.lookups.count(caller, Timestamp::now())
    }

    async fn may_invite(&self, caller: Uuid, target: Shared) -> DomainResult<()> {
        self.access(caller, target, Role::Owner).await.map(drop)
    }

    pub async fn invite(
        &self,
        caller: Uuid,
        target: Shared,
        member: NewMember,
    ) -> DomainResult<()> {
        self.may_invite(caller, target).await?;
        grantable(member.role)?;
        let length = member.invited_as.chars().count();
        if length == 0 || length > MAX_INVITED_AS {
            return Err(
                DomainError::validation("Enter a username or an email address.")
                    .with_field("account"),
            );
        }
        if member.account == caller {
            return Err(DomainError::validation("This is your own account.").with_field("account"));
        }
        let own = self.shares.members(caller, target).await?;
        if own.iter().filter(|member| !member.inherited).count() >= MAX_MEMBERS {
            return Err(DomainError::business_rule(
                format!(
                    "A {} can be shared with at most {MAX_MEMBERS} people.",
                    target.kind()
                ),
                "TOO_MANY_MEMBERS",
            ));
        }
        if !self.shares.invite(caller, target, &member).await? {
            return Err(DomainError::business_rule(
                "This person is a member or invited already.",
                "ALREADY_MEMBER",
            ));
        }
        Ok(())
    }

    pub async fn set_role(
        &self,
        caller: Uuid,
        target: Shared,
        account: Uuid,
        role: Role,
    ) -> DomainResult<()> {
        self.access(caller, target, Role::Owner).await?;
        grantable(role)?;
        found(
            self.shares.set_role(caller, target, account, role).await?,
            account,
        )
    }

    /// The owner removes anyone else; a member removes only themselves.
    pub async fn remove(&self, caller: Uuid, target: Shared, account: Uuid) -> DomainResult<()> {
        let access = self.access(caller, target, Role::Viewer).await?;
        if account == access.owner {
            return Err(DomainError::business_rule(
                format!(
                    "The owner cannot leave a {}. Delete it, or remove the other people.",
                    target.kind()
                ),
                "OWNER_STAYS",
            ));
        }
        if caller != access.owner && caller != account {
            return Err(DomainError::forbidden(format!(
                "Only the owner of the {} can do this.",
                target.kind()
            )));
        }
        found(
            self.shares.remove(access.owner, target, account).await?,
            account,
        )
    }

    pub async fn invitations(&self, caller: Uuid) -> DomainResult<Vec<Invitation>> {
        self.shares.invitations(caller).await
    }

    pub async fn accept(&self, caller: Uuid, invitation: Uuid) -> DomainResult<()> {
        open(self.shares.accept(caller, invitation).await?, invitation)
    }

    pub async fn decline(&self, caller: Uuid, invitation: Uuid) -> DomainResult<()> {
        open(self.shares.decline(caller, invitation).await?, invitation)
    }
}

pub(crate) fn grantable(role: Role) -> DomainResult<()> {
    if role == Role::Owner {
        return Err(DomainError::validation("Choose editor or viewer.").with_field("role"));
    }
    Ok(())
}

pub(crate) fn found(changed: bool, account: Uuid) -> DomainResult<()> {
    changed
        .then_some(())
        .ok_or_else(|| DomainError::not_found("Member", account.to_string()))
}

pub(crate) fn open(changed: bool, invitation: Uuid) -> DomainResult<()> {
    changed
        .then_some(())
        .ok_or_else(|| DomainError::not_found("Invitation", invitation.to_string()))
}
