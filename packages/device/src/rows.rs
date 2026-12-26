//! What one record holds. A row is encrypted and uploaded as a whole.

use std::collections::{BTreeMap, BTreeSet};

use jiff::Timestamp;
use jiff::civil::Date;
use milestones_core::{
    ActivitySource, AppLinks, Attachment, DomainError, DomainResult, Edit, FieldOption, FieldValue,
    Iteration, IterationSchedule, ProjectField, ProjectHeader, ProjectStatus, ProjectView, Record,
    Shared, WipLimit, WorkHeader, WorkParent,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// How many edits of its tasks a project can have since its owner last changed it.
const MAX_AHEAD: i64 = 1 << 40;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Totals {
    pub done: u64,
    pub total: u64,
}

/// Only the owner's devices write it. The revision, the status and the time of the last change in
/// it are those of the owner's last edit: [`ProgressRow`] has the current ones.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ProjectRow {
    pub header: ProjectHeader,
    pub assistant_excluded: bool,
    /// Progress by day in `YYYY-MM-DD`.
    pub samples: BTreeMap<String, Totals>,
}

/// The part of a project that changes with its tasks, under the ID of the project. Editors write it.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ProgressRow {
    pub revision: i64,
    pub updated_at: Timestamp,
    pub status: ProjectStatus,
}

/// A task or subtask.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct WorkRow {
    pub parent: WorkParent,
    pub item: WorkHeader,
    pub links: AppLinks,
    /// By field.
    pub values: BTreeMap<Uuid, FieldValue>,
    /// The manual position in each view.
    pub ranks: BTreeMap<Uuid, i64>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct FieldRow {
    pub field: ProjectField,
    pub options: Vec<FieldOption>,
    /// Options that were removed while a deleted task still refers to them.
    pub retired: Vec<FieldOption>,
    /// In ordinal order.
    pub iterations: Vec<Iteration>,
    pub schedule: Option<IterationSchedule>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ViewRow {
    pub view: ProjectView,
    pub limits: Vec<WipLimit>,
}

/// Each file has a key of its own, which travels with the name of the file. Sharing the project or
/// replacing the key of the account leaves the file as it is.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct AttachmentRow {
    pub item: Attachment,
    /// `None` until the file was encrypted, which happens while encryption is turned on.
    pub key: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Comment {
    pub id: Uuid,
    pub task: Uuid,
    pub author: Uuid,
    pub body: String,
    pub created_at: Timestamp,
    /// Who was assigned to the task, and who is mentioned.
    pub concerned: Concerned,
}

/// Whom a change concerns. The device that makes the change says so, because later the records no
/// longer tell: what was new in a text, or who was in the project.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Concerned {
    pub assigned: Vec<Uuid>,
    pub mentioned: Vec<Uuid>,
}

/// One entry in the history of a record.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Event {
    pub record: Uuid,
    pub revision: i64,
    pub actor: Uuid,
    pub at: Timestamp,
    pub source: Option<ActivitySource>,
    pub fields: Vec<String>,
    /// Who is newly assigned or mentioned.
    pub concerned: Concerned,
}

/// What the account chose to be told from a time on.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Choice {
    pub since: Timestamp,
    pub assigned: bool,
    pub mentioned: bool,
    pub commented: bool,
    pub muted: Vec<Uuid>,
}

/// The owner's decision about direct access to one group. An old project seat alone does not
/// distinguish a direct invitation from access through its goal.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum DirectGrant {
    Invited,
    Removed,
    Confirm,
}

/// What the owner made a group for. The server also says so, and could name something private.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Share {
    pub target: Shared,
    /// Nothing is sealed for the group anymore, even when the server brings it back.
    pub ended: bool,
}

/// The only one has the ID of the account. The notifications are not in it: a device finds them in
/// the records it reads, so the server does not see when somebody is told something.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Inbox {
    /// What this account called each contact when it first confirmed their sharing key.
    /// RSAuth fingerprints include both the account and its public key.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub contacts: BTreeMap<String, String>,
    /// By group. A group that is missing here is not one that the owner made.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub shares: BTreeMap<Uuid, Share>,
    /// Group, then account. Only the owner's devices can read or change these decisions.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub grants: BTreeMap<Uuid, BTreeMap<Uuid, DirectGrant>>,
    /// Oldest first.
    pub choices: Vec<Choice>,
    pub read: BTreeSet<Uuid>,
}

impl ProjectRow {
    pub fn record(&self) -> &Record {
        self.header.record()
    }

    pub fn id(&self) -> Uuid {
        self.header.id()
    }

    pub fn progress(&self) -> ProgressRow {
        ProgressRow {
            revision: self.record().revision(),
            updated_at: self.record().updated_at(),
            status: self.header.status(),
        }
    }

    /// Brings the project to the state of its tasks. An editor's device could write any revision:
    /// one that this project cannot have reached is not used, or the owner could not edit it.
    pub fn advance_to(&mut self, progress: ProgressRow) -> DomainResult<()> {
        let record = *self.record();
        let ahead = progress.revision.saturating_sub(record.revision());
        if record.is_deleted() || !(0..=MAX_AHEAD).contains(&ahead) {
            return Ok(());
        }
        let record = Record::restore(
            record.owner(),
            record.id(),
            record.created_at(),
            progress.updated_at.max(record.updated_at()),
            progress.revision,
            None,
        )?;
        self.header = ProjectHeader::restore(
            record,
            self.header.goal_id(),
            self.header.fields().clone(),
            progress.status,
        )?;
        Ok(())
    }
}

impl WorkRow {
    pub fn new(parent: WorkParent, item: WorkHeader) -> Self {
        Self {
            parent,
            item,
            links: AppLinks::default(),
            values: BTreeMap::new(),
            ranks: BTreeMap::new(),
        }
    }

    pub fn record(&self) -> &Record {
        self.item.record()
    }

    pub fn id(&self) -> Uuid {
        self.item.id()
    }

    pub fn is_task(&self) -> bool {
        matches!(self.parent, WorkParent::Project(_))
    }

    pub fn is_live(&self) -> bool {
        !self.record().is_deleted()
    }

    pub fn date_value(&self, field: Uuid) -> Option<Date> {
        match self.values.get(&field) {
            Some(FieldValue::Date(date)) => Some(*date),
            _ => None,
        }
    }
}

impl AttachmentRow {
    pub fn record(&self) -> &Record {
        self.item.record()
    }

    pub fn delete(&mut self, edit: Edit) -> DomainResult<()> {
        self.item.delete(edit)
    }
}

impl FieldRow {
    pub fn record(&self) -> &Record {
        self.field.record()
    }

    pub fn delete(&mut self, edit: Edit) -> DomainResult<()> {
        self.field.delete(edit)
    }
}

impl ViewRow {
    pub fn record(&self) -> &Record {
        self.view.record()
    }

    pub fn delete(&mut self, edit: Edit) -> DomainResult<()> {
        self.view.delete(edit)
    }
}

/// `in_progress` for `InProgress`.
pub fn name(value: impl Serialize) -> DomainResult<String> {
    let value = serde_json::to_value(value)
        .map_err(|error| DomainError::internal("device.variant.name", error))?;
    let variant = value
        .as_str()
        .ok_or_else(|| DomainError::internal("device.variant.name", "not a plain variant"))?;
    let mut name = String::with_capacity(variant.len() + 2);
    for letter in variant.chars() {
        if letter.is_ascii_uppercase() && !name.is_empty() {
            name.push('_');
        }
        name.push(letter.to_ascii_lowercase());
    }
    Ok(name)
}
