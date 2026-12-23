//! What an account is told about the work it shares. The repositories that store a change also
//! store its notifications, in the same transaction.

use std::fmt;
use std::str::FromStr;

use async_trait::async_trait;
use jiff::Timestamp;
use uuid::Uuid;

use crate::{DomainResult, PaginatedResult, PaginationOptions};

/// How long an account can look back.
pub const NOTIFICATION_DAYS: i64 = 90;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotificationKind {
    /// Someone assigned the account to a task or subtask.
    Assigned,
    /// Someone wrote the account's `@username` in a comment or description.
    Mentioned,
    /// Someone commented on a task the account is assigned to.
    Commented,
}

impl NotificationKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Assigned => "assigned",
            Self::Mentioned => "mentioned",
            Self::Commented => "commented",
        }
    }
}

impl fmt::Display for NotificationKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for NotificationKind {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "assigned" => Ok(Self::Assigned),
            "mentioned" => Ok(Self::Mentioned),
            "commented" => Ok(Self::Commented),
            other => Err(other.to_owned()),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Notification {
    pub id: Uuid,
    pub kind: NotificationKind,
    pub actor: Uuid,
    pub project: Uuid,
    pub project_title: String,
    /// A task or subtask.
    pub work: Uuid,
    pub work_title: String,
    pub read: bool,
    pub created_at: Timestamp,
}

/// What an account wants to be told. It applies to what happens from then on.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NotificationSettings {
    pub assigned: bool,
    pub mentioned: bool,
    pub commented: bool,
    /// Projects the account hears nothing from.
    pub muted: Vec<Uuid>,
}

#[async_trait]
pub trait NotificationRepository: Send + Sync {
    /// Newest first, without those of tasks the account can no longer open.
    async fn list(
        &self,
        account: Uuid,
        unread: bool,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Notification>>;

    /// `false` when the account has no such notification.
    async fn set_read(&self, account: Uuid, id: Uuid, read: bool) -> DomainResult<bool>;

    async fn read_all(&self, account: Uuid) -> DomainResult<()>;

    async fn settings(&self, account: Uuid) -> DomainResult<NotificationSettings>;

    /// Ignores muted projects the account cannot open.
    async fn save_settings(
        &self,
        account: Uuid,
        settings: &NotificationSettings,
    ) -> DomainResult<()>;
}
