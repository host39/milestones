//! What one record holds. A row is encrypted and uploaded as a whole.

use std::collections::BTreeMap;

use jiff::Timestamp;
use jiff::civil::Date;
use milestones_core::{
    ActivitySource, AppLinks, Attachment, DomainResult, Edit, FieldOption, FieldValue, Iteration,
    IterationSchedule, ProjectField, ProjectHeader, ProjectView, Record, WipLimit, WorkHeader,
    WorkParent,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Totals {
    pub done: u64,
    pub total: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ProjectRow {
    pub header: ProjectHeader,
    pub assistant_excluded: bool,
    /// Progress by day in `YYYY-MM-DD`.
    pub samples: BTreeMap<String, Totals>,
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

/// A question to the assistant and its answer.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Chat {
    pub id: Uuid,
    pub created_at: Timestamp,
    pub prompt: String,
    pub reply: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Comment {
    pub id: Uuid,
    pub task: Uuid,
    pub author: Uuid,
    pub body: String,
    pub created_at: Timestamp,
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
}

impl ProjectRow {
    pub fn record(&self) -> &Record {
        self.header.record()
    }

    pub fn id(&self) -> Uuid {
        self.header.id()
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
