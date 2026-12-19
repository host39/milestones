//! The owner-scoped projection of Milestones records for a Taskies peer.

use async_trait::async_trait;
use uuid::Uuid;

use crate::{AppLinks, DomainError, DomainResult, Priority};

pub const MAX_PULL: u32 = 100;
pub const MAX_SEQUENCE: i64 = (1_i64 << 53) - 1;

#[derive(Debug)]
pub struct PullPage {
    pub cursor: i64,
    pub records: Vec<PullRecord>,
    pub more: bool,
}

#[derive(Debug)]
pub struct PullRecord {
    pub id: Uuid,
    pub kind: Kind,
    pub sequence: i64,
    pub created_at: i64,
    pub updated_at: i64,
    pub fields: Option<Fields>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Project,
    Task,
    Label,
}

#[derive(Debug)]
pub enum Fields {
    Project {
        title: String,
    },
    Task {
        project: Uuid,
        parent: Option<Uuid>,
        title: String,
        notes: String,
        start: Option<String>,
        due: Option<String>,
        priority: Priority,
        completed_at: Option<i64>,
        order: i64,
        labels: Vec<Uuid>,
        links: AppLinks,
    },
    Label {
        name: String,
    },
}

pub fn cursor(value: i64) -> DomainResult<i64> {
    if (0..=MAX_SEQUENCE).contains(&value) {
        Ok(value)
    } else {
        Err(DomainError::validation(
            "Use a nonnegative JavaScript-safe sync cursor.",
        ))
    }
}

#[async_trait]
pub trait PullRepository: Send + Sync {
    async fn pull(&self, owner: Uuid, after: i64) -> DomainResult<PullPage>;
}
