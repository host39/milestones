//! What a person asked the assistant, and what it answered.

use async_trait::async_trait;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::DomainResult;

/// An account keeps this many answers, the newest ones.
pub const RETAINED_REPLIES: usize = 20;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AssistantReply {
    pub id: Uuid,
    pub created_at: Timestamp,
    pub prompt: String,
    pub reply: String,
}

#[async_trait]
pub trait AssistantReplyRepository: Send + Sync {
    /// Newest first.
    async fn list(&self, owner: Uuid) -> DomainResult<Vec<AssistantReply>>;

    /// Does nothing when the ID is already saved.
    async fn save(&self, owner: Uuid, reply: AssistantReply) -> DomainResult<()>;

    async fn clear(&self, owner: Uuid) -> DomainResult<()>;
}
