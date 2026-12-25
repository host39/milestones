//! What the owner and editors say about how a goal or project is going.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;
use std::sync::Arc;

use async_trait::async_trait;
use jiff::Timestamp;
use uuid::Uuid;

use crate::shared::text::message;
use crate::{
    Access, DomainError, DomainResult, PaginatedResult, PaginationOptions, Role, Schedule, Shared,
};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum UpdateState {
    OnTrack,
    AtRisk,
    OffTrack,
    Complete,
}

impl UpdateState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OnTrack => "on_track",
            Self::AtRisk => "at_risk",
            Self::OffTrack => "off_track",
            Self::Complete => "complete",
        }
    }
}

impl fmt::Display for UpdateState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for UpdateState {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "on_track" => Ok(Self::OnTrack),
            "at_risk" => Ok(Self::AtRisk),
            "off_track" => Ok(Self::OffTrack),
            "complete" => Ok(Self::Complete),
            other => Err(other.to_owned()),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct StatusUpdateFields {
    pub state: UpdateState,
    /// Markdown, or empty.
    pub note: String,
    /// The start and target dates the author expects.
    pub schedule: Schedule,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct StatusUpdate {
    pub id: Uuid,
    pub target: Shared,
    pub author: Uuid,
    pub fields: StatusUpdateFields,
    pub created_at: Timestamp,
    pub edited_at: Option<Timestamp>,
}

#[async_trait]
pub trait StatusUpdateRepository: Send + Sync {
    /// Newest first.
    async fn list(
        &self,
        owner: Uuid,
        target: Shared,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<StatusUpdate>>;

    /// The newest one of every goal and project the account can open.
    async fn latest(&self, account: Uuid) -> DomainResult<Vec<StatusUpdate>>;

    async fn author(&self, owner: Uuid, target: Shared, id: Uuid) -> DomainResult<Option<Uuid>>;

    /// `false` when the goal or project is gone.
    async fn add(&self, owner: Uuid, update: &StatusUpdate) -> DomainResult<bool>;

    async fn change(
        &self,
        owner: Uuid,
        target: Shared,
        id: Uuid,
        fields: &StatusUpdateFields,
        at: Timestamp,
    ) -> DomainResult<bool>;

    async fn delete(&self, owner: Uuid, target: Shared, id: Uuid) -> DomainResult<bool>;
}

pub struct StatusUpdateService {
    updates: Arc<dyn StatusUpdateRepository>,
}

impl StatusUpdateService {
    pub fn new(updates: Arc<dyn StatusUpdateRepository>) -> Self {
        Self { updates }
    }

    pub async fn list(
        &self,
        access: Access,
        target: Shared,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<StatusUpdate>> {
        self.updates.list(access.owner, target, page).await
    }

    pub async fn latest(&self, account: Uuid) -> DomainResult<Vec<StatusUpdate>> {
        self.updates.latest(account).await
    }

    pub async fn add(
        &self,
        access: Access,
        target: Shared,
        fields: StatusUpdateFields,
        at: Timestamp,
    ) -> DomainResult<StatusUpdate> {
        let update = StatusUpdate {
            id: crate::clock::identifier(),
            target,
            author: access.actor,
            fields: checked(fields)?,
            // The database keeps microseconds.
            created_at: Timestamp::from_microsecond(at.as_microsecond()).map_err(|error| {
                DomainError::internal("status-updates.timestamp.invalid", error)
            })?,
            edited_at: None,
        };
        if !self.updates.add(access.owner, &update).await? {
            return Err(DomainError::not_found(
                "Goal or project",
                target.id().to_string(),
            ));
        }
        Ok(update)
    }

    pub async fn change(
        &self,
        access: Access,
        target: Shared,
        id: Uuid,
        fields: StatusUpdateFields,
        at: Timestamp,
    ) -> DomainResult<()> {
        self.own(access, target, id).await?;
        let fields = checked(fields)?;
        found(
            self.updates
                .change(access.owner, target, id, &fields, at)
                .await?,
            id,
        )
    }

    pub async fn delete(&self, access: Access, target: Shared, id: Uuid) -> DomainResult<()> {
        self.own(access, target, id).await?;
        found(self.updates.delete(access.owner, target, id).await?, id)
    }

    /// Only the author and the owner change or delete an update.
    async fn own(&self, access: Access, target: Shared, id: Uuid) -> DomainResult<()> {
        let author = self.updates.author(access.owner, target, id).await?;
        found(author.is_some(), id)?;
        if access.role != Role::Owner && author != Some(access.actor) {
            return Err(DomainError::forbidden(
                "Only its author or the owner can change this update.",
            ));
        }
        Ok(())
    }
}

fn checked(fields: StatusUpdateFields) -> DomainResult<StatusUpdateFields> {
    let note = message(&fields.note).ok_or_else(|| {
        DomainError::validation("Enter a note of up to 2,000 characters.").with_field("note")
    })?;
    Ok(StatusUpdateFields { note, ..fields })
}

fn found(exists: bool, id: Uuid) -> DomainResult<()> {
    exists
        .then_some(())
        .ok_or_else(|| DomainError::not_found("Status update", id.to_string()))
}
