use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{DomainError, DomainResult, TaskStatus};

pub const MAX_WIP_COLUMNS: usize = 100;
pub const MAX_WIP_ITEMS: u32 = 100_000;

#[derive(Clone, Copy, Debug)]
pub struct MissingWipLimit {
    pub option_id: Uuid,
    pub field_revision: i64,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum WipLane {
    Status(TaskStatus),
    SingleSelect(Uuid),
    Iteration(Uuid),
    Unassigned,
}

impl WipLane {
    pub fn key(self) -> (&'static str, Uuid) {
        match self {
            Self::Status(TaskStatus::Todo) => ("todo", Uuid::nil()),
            Self::Status(TaskStatus::InProgress) => ("in_progress", Uuid::nil()),
            Self::Status(TaskStatus::Done) => ("done", Uuid::nil()),
            Self::SingleSelect(id) => ("single_select", id),
            Self::Iteration(id) => ("iteration", id),
            Self::Unassigned => ("unassigned", Uuid::nil()),
        }
    }

    pub fn from_key(kind: &str, id: Uuid) -> Option<Self> {
        Some(match (kind, id.is_nil()) {
            ("todo", true) => Self::Status(TaskStatus::Todo),
            ("in_progress", true) => Self::Status(TaskStatus::InProgress),
            ("done", true) => Self::Status(TaskStatus::Done),
            ("single_select", false) => Self::SingleSelect(id),
            ("iteration", false) => Self::Iteration(id),
            ("unassigned", true) => Self::Unassigned,
            _ => return None,
        })
    }

    pub fn supports(self, custom: bool) -> bool {
        matches!(self, Self::Status(_)) != custom
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct WipLimit {
    pub lane: WipLane,
    pub max_items: u32,
}

impl WipLimit {
    pub fn validate(limits: &mut [Self]) -> DomainResult<()> {
        if limits.len() > MAX_WIP_COLUMNS
            || limits.iter().any(|limit| limit.max_items > MAX_WIP_ITEMS)
        {
            return Err(DomainError::validation(
                "Use at most 100 limits, each between 0 and 100000.",
            )
            .with_field("limits"));
        }
        limits.sort_unstable_by_key(|limit| limit.lane.key());
        if limits.windows(2).any(|pair| pair[0].lane == pair[1].lane) {
            return Err(
                DomainError::validation("Set at most one limit per column.").with_field("limits")
            );
        }
        Ok(())
    }
}
