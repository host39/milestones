use std::fs::File;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use async_trait::async_trait;
use jiff::Timestamp;
use milestones_core::domains::mcp::McpOutcome;
use milestones_core::{DomainError, DomainResult};
use milestones_tools::{ChangeLog, Claimed, Step};
use rsauth::vault::{Envelope, Keys, OsRandom};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::Result;
use crate::profile::{private_folder, write_private};

const UNDO: &str = "milestones/mcp-undo/v1";
const KIND: &str = "steps";
/// Older changes are forgotten.
const MAX_CHANGES: usize = 500;

/// A change that an AI client made or tried to make.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    pub id: Uuid,
    pub at: Timestamp,
    pub tool: String,
    pub record: Option<Uuid>,
    /// `started` when the result is not known.
    pub outcome: String,
    pub undone_at: Option<Timestamp>,
    /// Sealed, because it has earlier content of records.
    undo: Option<Envelope>,
}

impl Change {
    pub fn can_undo(&self) -> bool {
        self.undo.is_some() && self.undone_at.is_none()
    }
}

/// The log of changes in a file of its own.
#[derive(Clone)]
pub struct Changes(PathBuf);

impl Changes {
    pub fn new(path: PathBuf) -> Self {
        Self(path)
    }

    /// Oldest first.
    pub fn list(&self) -> Result<Vec<Change>> {
        match std::fs::read(&self.0) {
            Ok(text) => Ok(serde_json::from_slice(&text)
                .map_err(|error| std::io::Error::new(ErrorKind::InvalidData, error))?),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(error.into()),
        }
    }

    /// Several AI clients can each run this program.
    fn edit(&self, edit: impl FnOnce(&mut Vec<Change>)) -> Result<()> {
        if let Some(folder) = self.0.parent() {
            private_folder(folder)?;
        }
        let lock = File::create(self.0.with_extension("lock"))?;
        lock.lock()?;
        let mut changes = self.list()?;
        edit(&mut changes);
        let excess = changes.len().saturating_sub(MAX_CHANGES);
        changes.drain(..excess);
        let text = serde_json::to_vec(&changes).map_err(std::io::Error::from)?;
        write_private(&self.0, &text)
    }
}

#[derive(Default)]
struct Staged {
    change: Option<Change>,
    undone: Option<Uuid>,
}

/// The log during one call. The call can run again when another device was faster, so only
/// [`Session::save`] writes what came out of it.
pub(crate) struct Session {
    changes: Changes,
    keys: Keys,
    staged: Mutex<Staged>,
}

fn failed(error: impl std::fmt::Display) -> DomainError {
    DomainError::internal("mcp.changes.failed", error.to_string())
}

impl Session {
    pub fn new(changes: Changes, keys: Keys) -> Self {
        Self {
            changes,
            keys,
            staged: Mutex::default(),
        }
    }

    fn staged(&self) -> std::sync::MutexGuard<'_, Staged> {
        self.staged.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn save(&self) -> Result<()> {
        let Staged { change, undone } = std::mem::take(&mut *self.staged());
        let Some(change) = change else {
            return Ok(());
        };
        self.changes.edit(|changes| {
            for item in changes.iter_mut() {
                if Some(item.id) == undone {
                    item.undone_at = Some(change.at);
                }
            }
            if let Some(item) = changes.iter_mut().find(|item| item.id == change.id) {
                *item = change;
            }
        })
    }
}

#[async_trait]
impl ChangeLog for Session {
    async fn start(&self, tool: &str, record: Option<Uuid>) -> DomainResult<Uuid> {
        let mut staged = self.staged();
        staged.undone = None;
        if let Some(change) = &staged.change {
            return Ok(change.id);
        }
        let change = Change {
            id: Uuid::now_v7(),
            at: Timestamp::now(),
            tool: tool.to_owned(),
            record,
            outcome: "started".to_owned(),
            undone_at: None,
            undo: None,
        };
        let entry = change.clone();
        self.changes
            .edit(|changes| changes.push(entry))
            .map_err(failed)?;
        Ok(staged.change.insert(change).id)
    }

    async fn finish(
        &self,
        id: Uuid,
        record: Option<Uuid>,
        outcome: McpOutcome,
        undo: Option<&[Step]>,
    ) -> DomainResult<()> {
        let undo = undo
            .map(|steps| {
                let steps = serde_json::to_string(steps).map_err(failed)?;
                let sealed =
                    self.keys
                        .seal_json(&mut OsRandom, UNDO, KIND, &id.to_string(), &steps);
                sealed.map_err(failed)
            })
            .transpose()?;
        if let Some(change) = &mut self.staged().change {
            change.record = record.or(change.record);
            change.outcome = outcome.as_str().to_owned();
            change.undo = undo;
        }
        Ok(())
    }

    async fn claim(&self, id: Uuid) -> DomainResult<Option<Claimed>> {
        let changes = self.changes.list().map_err(failed)?;
        let Some(change) = changes.into_iter().find(|change| change.id == id) else {
            return Ok(None);
        };
        let (true, Some(undo)) = (change.can_undo(), &change.undo) else {
            return Ok(None);
        };
        // A key that was replaced since does not open it.
        let Ok(steps) = self.keys.open_json(UNDO, KIND, &id.to_string(), undo) else {
            return Ok(None);
        };
        let steps = serde_json::from_str(&steps).map_err(failed)?;
        self.staged().undone = Some(id);
        Ok(Some(Claimed {
            record: change.record,
            steps,
        }))
    }

    async fn release(&self, _: Uuid) -> DomainResult<()> {
        self.staged().undone = None;
        Ok(())
    }
}
