use async_trait::async_trait;
use jiff::Timestamp;
use milestones_core::domains::mcp::McpOutcome;
use milestones_core::{Attachment, DomainResult, WorkScope};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use uuid::Uuid;

/// One call that is part of taking a change back.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Step {
    pub tool: String,
    pub arguments: Value,
    /// Refuse to delete a project or task when something in it is newer than this. The revision does
    /// not show every change inside.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub untouched_since: Option<Timestamp>,
}

impl Step {
    pub(crate) fn new(tool: &str, arguments: Value) -> Self {
        Self {
            tool: tool.to_owned(),
            arguments,
            untouched_since: None,
        }
    }

    /// Sets what differs back to what it was. None when nothing differs.
    pub(crate) fn restore(
        tool: &str,
        mut arguments: Value,
        before: &Value,
        after: &Value,
        keys: &[&str],
    ) -> Option<Self> {
        let changed: Map<String, Value> = keys
            .iter()
            .filter(|key| before[**key] != after[**key])
            .map(|key| ((*key).to_owned(), before[*key].clone()))
            .collect();
        if changed.is_empty() {
            return None;
        }
        arguments["revision"] = after["revision"].clone();
        arguments.as_object_mut()?.extend(changed);
        Some(Self::new(tool, arguments))
    }
}

pub enum FileContent {
    Text(String),
    Image { media_type: String, bytes: Vec<u8> },
    Other { media_type: String, bytes: Vec<u8> },
}

/// What a tool answers.
pub struct Answer {
    pub record: Value,
    pub file: Option<FileContent>,
    /// Empty when the change cannot be taken back.
    pub undo: Vec<Step>,
}

impl From<Value> for Answer {
    fn from(record: Value) -> Self {
        Self {
            record,
            file: None,
            undo: Vec::new(),
        }
    }
}

impl Answer {
    pub(crate) fn undone_by(record: Value, undo: impl IntoIterator<Item = Step>) -> Self {
        Self {
            record,
            file: None,
            undo: undo.into_iter().collect(),
        }
    }

    /// A new record, which `tool` deletes again. `key` names its ID among the arguments.
    pub(crate) fn created(record: Value, tool: &str, key: &str, since: Timestamp) -> Self {
        let mut arguments = json!({"revision": record["revision"]});
        arguments[key] = record["id"].clone();
        let mut step = Step::new(tool, arguments);
        step.untouched_since = Some(since);
        Self::undone_by(record, [step])
    }
}

pub struct NewFile {
    pub name: String,
    pub media_type: String,
    pub bytes: Vec<u8>,
}

/// The contents of attached files.
#[async_trait]
pub trait Files: Send + Sync {
    async fn read(&self, attachment: &Attachment) -> DomainResult<Vec<u8>>;
    async fn add(
        &self,
        owner: Uuid,
        scope: WorkScope,
        file: NewFile,
        at: Timestamp,
    ) -> DomainResult<Attachment>;
}

#[derive(Clone)]
pub struct Claimed {
    pub record: Option<Uuid>,
    pub steps: Vec<Step>,
}

pub struct Undone {
    pub record: Option<Uuid>,
    /// Steps that no longer could run.
    pub skipped: usize,
}

/// The changes of one connection.
#[async_trait]
pub trait ChangeLog: Send + Sync {
    async fn start(&self, tool: &str, record: Option<Uuid>) -> DomainResult<Uuid>;
    async fn finish(
        &self,
        change: Uuid,
        record: Option<Uuid>,
        outcome: McpOutcome,
        undo: Option<&[Step]>,
    ) -> DomainResult<()>;
    /// The steps that take a change back. Only the first claim of a change gets them.
    async fn claim(&self, change: Uuid) -> DomainResult<Option<Claimed>>;
    async fn release(&self, change: Uuid) -> DomainResult<()>;
}
