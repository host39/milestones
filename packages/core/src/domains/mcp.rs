//! What an account lets AI clients reach over MCP, and the record of what they did.

use std::sync::Arc;

use async_trait::async_trait;
use jiff::Timestamp;
use serde_json::Value;
use uuid::{Uuid, Variant, Version};

use crate::{DomainError, DomainResult, PaginatedResult, PaginationOptions};

/// One account's pause state and defaults for new OAuth connections.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct McpSettings {
    pub enabled: bool,
    /// Offer the tools that delete records or change many at once.
    pub allow_destructive: bool,
    /// None selects every project, including later ones.
    pub projects: Option<Vec<Uuid>>,
}

impl McpSettings {
    pub const MAX_PROJECTS: usize = 100;

    pub fn new(
        enabled: bool,
        allow_destructive: bool,
        mut projects: Option<Vec<Uuid>>,
    ) -> DomainResult<Self> {
        if let Some(ids) = &mut projects {
            ids.sort_unstable();
            let valid = (1..=Self::MAX_PROJECTS).contains(&ids.len())
                && ids.windows(2).all(|pair| pair[0] != pair[1])
                && ids.iter().all(|id| {
                    id.get_variant() == Variant::RFC4122
                        && id.get_version() == Some(Version::SortRand)
                });
            if !valid {
                return Err(
                    DomainError::validation("Choose 1 to 100 different projects.")
                        .with_field("projectIds"),
                );
            }
        }
        Ok(Self {
            enabled,
            allow_destructive,
            projects,
        })
    }
}

/// The access in effect for one request. Projects kept out of the Assistant stay out here too.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct McpGrant {
    /// Live projects in reach, in ID order.
    pub projects: Vec<Uuid>,
    /// The account did not limit MCP to selected projects.
    pub every_project: bool,
    pub allow_destructive: bool,
}

pub fn guard_creation_undo(blockers: &[impl AsRef<str>]) -> DomainResult<()> {
    if blockers.is_empty() {
        return Ok(());
    }
    let blockers: Vec<_> = blockers.iter().map(AsRef::as_ref).collect();
    Err(DomainError::business_rule(
        format!(
            "Undo would affect {} added or changed since creation. Review the content before deleting.",
            blockers.join(", ")
        ),
        "CHANGED_SINCE",
    ))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum McpOutcome {
    /// The process stopped, or the log could not be updated, before the result was known.
    Started,
    Succeeded,
    Failed,
}

impl McpOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Started => "started",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct McpAction {
    pub id: Uuid,
    pub token_id: Uuid,
    /// The record the call named, or the one it created.
    pub record_id: Option<Uuid>,
    pub tool: String,
    pub outcome: McpOutcome,
    pub occurred_at: Timestamp,
    pub can_undo: bool,
    pub undone_at: Option<Timestamp>,
}

/// How to take a change back.
#[derive(Clone, Debug, PartialEq)]
pub struct McpUndo {
    /// The record that the change was about.
    pub record_id: Option<Uuid>,
    /// Calls of the tools, which only the tools understand.
    pub steps: Value,
}

#[async_trait]
pub trait McpRepository: Send + Sync {
    async fn settings(&self, owner: Uuid) -> DomainResult<Option<McpSettings>>;
    /// Returns false, and saves nothing, when a selected project is not a live project of the owner.
    async fn save_settings(&self, owner: Uuid, settings: &McpSettings) -> DomainResult<bool>;
    async fn grant(&self, owner: Uuid, token: Uuid) -> DomainResult<Option<McpGrant>>;
    async fn record_connection(
        &self,
        owner: Uuid,
        token: Uuid,
        expires_at: i64,
        limits: &McpSettings,
        resume: bool,
    ) -> DomainResult<bool>;
    async fn connection_ids(&self, owner: Uuid) -> DomainResult<Vec<Uuid>>;
    async fn connected(&self, owner: Uuid, token: Uuid) -> DomainResult<bool>;
    async fn disconnect(&self, owner: Uuid, token: Option<Uuid>) -> DomainResult<Vec<Uuid>>;
    async fn forget_connection(&self, owner: Uuid, token: Uuid) -> DomainResult<()>;
    /// Every live project, for a change by the account itself.
    async fn own_projects(&self, owner: Uuid) -> DomainResult<Vec<Uuid>>;
    async fn start_action(&self, owner: Uuid, action: &McpAction) -> DomainResult<()>;
    /// Keeps `undo` only for an account that is not encrypted, because it has content of records.
    async fn finish_action(
        &self,
        owner: Uuid,
        id: Uuid,
        record: Option<Uuid>,
        outcome: McpOutcome,
        undo: Option<Value>,
    ) -> DomainResult<()>;
    /// Marks a change as undone, once. With a token, only a change by that token.
    async fn claim_undo(
        &self,
        owner: Uuid,
        id: Uuid,
        token: Option<Uuid>,
    ) -> DomainResult<Option<McpUndo>>;
    async fn release_undo(&self, owner: Uuid, id: Uuid) -> DomainResult<()>;
    async fn actions(
        &self,
        owner: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<McpAction>>;
}

pub struct McpService {
    repository: Arc<dyn McpRepository>,
}

impl McpService {
    pub fn new(repository: Arc<dyn McpRepository>) -> Self {
        Self { repository }
    }

    pub async fn settings(&self, owner: Uuid) -> DomainResult<McpSettings> {
        Ok(self.repository.settings(owner).await?.unwrap_or_default())
    }

    pub async fn save_settings(&self, owner: Uuid, settings: &McpSettings) -> DomainResult<()> {
        if self.repository.save_settings(owner, settings).await? {
            return Ok(());
        }
        Err(DomainError::validation("Choose projects that you own.").with_field("projectIds"))
    }

    /// None while the account has MCP off.
    pub async fn grant(&self, owner: Uuid, token: Uuid) -> DomainResult<Option<McpGrant>> {
        self.repository.grant(owner, token).await
    }

    pub async fn record_connection(
        &self,
        owner: Uuid,
        token: Uuid,
        expires_at: i64,
        limits: &McpSettings,
        resume: bool,
    ) -> DomainResult<()> {
        if self
            .repository
            .record_connection(owner, token, expires_at, limits, resume)
            .await?
        {
            return Ok(());
        }
        Err(DomainError::validation("Choose projects that you own.").with_field("projectIds"))
    }

    pub async fn connection_ids(&self, owner: Uuid) -> DomainResult<Vec<Uuid>> {
        self.repository.connection_ids(owner).await
    }

    pub async fn connected(&self, owner: Uuid, token: Uuid) -> DomainResult<bool> {
        self.repository.connected(owner, token).await
    }

    pub async fn disconnect(&self, owner: Uuid, token: Option<Uuid>) -> DomainResult<Vec<Uuid>> {
        self.repository.disconnect(owner, token).await
    }

    pub async fn forget_connection(&self, owner: Uuid, token: Uuid) -> DomainResult<()> {
        self.repository.forget_connection(owner, token).await
    }

    /// What the account itself may do.
    pub async fn own_grant(&self, owner: Uuid) -> DomainResult<McpGrant> {
        Ok(McpGrant {
            projects: self.repository.own_projects(owner).await?,
            every_project: true,
            allow_destructive: true,
        })
    }

    /// Record a change before it runs, so none can happen without a trace.
    pub async fn start_action(
        &self,
        owner: Uuid,
        token_id: Uuid,
        tool: &str,
        record_id: Option<Uuid>,
    ) -> DomainResult<Uuid> {
        let action = McpAction {
            id: crate::clock::identifier(),
            token_id,
            record_id,
            tool: tool.to_owned(),
            outcome: McpOutcome::Started,
            occurred_at: crate::clock::now(),
            can_undo: false,
            undone_at: None,
        };
        self.repository.start_action(owner, &action).await?;
        Ok(action.id)
    }

    pub async fn finish_action(
        &self,
        owner: Uuid,
        id: Uuid,
        record_id: Option<Uuid>,
        outcome: McpOutcome,
        undo: Option<Value>,
    ) -> DomainResult<()> {
        self.repository
            .finish_action(owner, id, record_id, outcome, undo)
            .await
    }

    pub async fn claim_undo(
        &self,
        owner: Uuid,
        id: Uuid,
        token: Option<Uuid>,
    ) -> DomainResult<Option<McpUndo>> {
        self.repository.claim_undo(owner, id, token).await
    }

    /// Nothing was undone after all, so it can be tried again.
    pub async fn release_undo(&self, owner: Uuid, id: Uuid) -> DomainResult<()> {
        self.repository.release_undo(owner, id).await
    }

    pub async fn actions(
        &self,
        owner: Uuid,
        page: PaginationOptions,
    ) -> DomainResult<PaginatedResult<McpAction>> {
        self.repository.actions(owner, page).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_selection_names_distinct_projects_and_never_means_all() {
        let id = crate::clock::identifier();
        for ids in [vec![], vec![id, id], vec![Uuid::nil()], vec![id; 101]] {
            assert!(McpSettings::new(true, false, Some(ids)).is_err());
        }
        assert!(McpSettings::new(true, false, Some(vec![id])).is_ok());
        assert!(!McpSettings::default().enabled);
    }
}
