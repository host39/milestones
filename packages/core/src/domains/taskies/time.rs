use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{AppLink, DomainError, DomainResult, domains::taskies::MAX_SEQUENCE};

const MAX_TIME: i64 = 253_402_300_799_999;
const MAX_ENTRIES: usize = 250;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TimeEntry {
    pub id: String,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub paused_at: Option<i64>,
    pub paused_ms: i64,
    pub note: String,
    pub created_at: i64,
    pub updated_at: i64,
}

impl TimeEntry {
    fn valid(&self) -> bool {
        !self.id.is_empty()
            && self.id.chars().count() <= 200
            && !self.id.chars().any(char::is_control)
            && !self.note.contains('\0')
            && self.note.chars().count() <= 1_000
            && valid_time(self.started_at)
            && valid_time(self.created_at)
            && valid_time(self.updated_at)
            && (0..=MAX_SEQUENCE).contains(&self.paused_ms)
            && self
                .ended_at
                .is_none_or(|end| valid_time(end) && end >= self.started_at)
            && self.paused_at.is_none_or(|pause| {
                self.ended_at.is_none() && valid_time(pause) && pause >= self.started_at
            })
    }

    pub fn elapsed_ms(&self) -> Option<i64> {
        self.ended_at.map(|end| {
            (end - self.started_at)
                .saturating_sub(self.paused_ms)
                .max(0)
        })
    }
}

fn valid_time(time: i64) -> bool {
    (0..=MAX_TIME).contains(&time)
}

pub struct TimeImport {
    pub task: Uuid,
    pub base: i64,
    pub reference: AppLink,
    pub source_owner: Uuid,
    pub task_created_at: i64,
    pub generation: i64,
    pub entries: Vec<TimeEntry>,
}

impl TimeImport {
    pub fn validate(&mut self) -> DomainResult<()> {
        if self.source_owner.is_nil()
            || !(1..=MAX_SEQUENCE).contains(&self.base)
            || !(1..=MAX_SEQUENCE).contains(&self.generation)
            || !valid_time(self.task_created_at)
            || self.entries.len() > MAX_ENTRIES
            || self.entries.iter().any(|entry| !entry.valid())
        {
            return Err(DomainError::validation(
                "Use a complete, valid Taskies time snapshot.",
            ));
        }
        self.entries.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        if self
            .entries
            .windows(2)
            .any(|entries| entries[0].id == entries[1].id)
        {
            return Err(DomainError::validation(
                "Taskies time entry IDs must be unique.",
            ));
        }
        Ok(())
    }
}
