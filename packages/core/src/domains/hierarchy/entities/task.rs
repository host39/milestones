use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::domains::hierarchy::entities::{title, validate_text};
use crate::{DomainError, DomainResult, Edit, Record, TaskDetails};

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub enum TaskStatus {
    Todo,
    InProgress,
    Done,
}

#[derive(Debug, Default, Eq, PartialEq)]
pub struct Progress {
    pub done: usize,
    pub total: usize,
}

impl Progress {
    pub(crate) fn count(statuses: impl Iterator<Item = TaskStatus>) -> Self {
        let mut progress = Self::default();
        for status in statuses {
            progress.total += 1;
            progress.done += usize::from(status == TaskStatus::Done);
        }
        progress
    }
}

impl TaskStatus {
    pub fn changes_progress(self, next: Self) -> bool {
        (self == Self::Done) != (next == Self::Done)
    }
}

/// Siblings under a project are tasks. Siblings under a task are leaf subtasks.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum WorkParent {
    Project(Uuid),
    Task { project_id: Uuid, task_id: Uuid },
}

impl WorkParent {
    pub fn project_id(self) -> Uuid {
        match self {
            Self::Project(id) => id,
            Self::Task { project_id, .. } => project_id,
        }
    }

    pub fn in_project(self, project_id: Uuid) -> Self {
        match self {
            Self::Project(_) => Self::Project(project_id),
            Self::Task { task_id, .. } => Self::Task {
                project_id,
                task_id,
            },
        }
    }

    pub fn task_id(self) -> Option<Uuid> {
        match self {
            Self::Project(_) => None,
            Self::Task { task_id, .. } => Some(task_id),
        }
    }

    pub fn id(self) -> Uuid {
        self.task_id().unwrap_or(self.project_id())
    }

    /// Additions check the immediate parent's revision. A removal or change across
    /// Done targets a child and advances the locked parent at the child's edit time.
    pub fn advance(self, record: Record, edit: Edit) -> DomainResult<Record> {
        if record.id() != self.id() {
            return Err(DomainError::not_found("Parent", self.id().to_string()));
        }
        if edit.id == self.id() {
            record.checked(edit, true)
        } else {
            record.related(edit)
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct WorkFields {
    pub title: String,
    pub details: TaskDetails,
    pub order: u32,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct WorkHeader {
    record: Record,
    fields: WorkFields,
    status: TaskStatus,
    assignees: Vec<Uuid>,
}

impl WorkHeader {
    pub fn new(record: Record, fields: WorkFields) -> DomainResult<Self> {
        Self::restore(record, fields, TaskStatus::Todo)
    }

    pub fn restore(
        record: Record,
        mut fields: WorkFields,
        status: TaskStatus,
    ) -> DomainResult<Self> {
        validate_text("title", &fields.title)?;
        validate_text("description", &fields.details.description)?;
        fields.title = title(&fields.title)?;
        Ok(Self {
            record,
            fields,
            status,
            assignees: Vec::new(),
        })
    }

    pub fn with_assignees(mut self, assignees: Vec<Uuid>) -> Self {
        self.assignees = assignees;
        self
    }

    /// Replaces who works on the item. Expects distinct accounts in ascending order.
    pub fn assign(&mut self, edit: Edit, assignees: Vec<Uuid>) -> DomainResult<()> {
        self.record.replace(edit, &mut self.assignees, assignees)
    }

    pub fn update(
        &mut self,
        edit: Edit,
        fields: WorkFields,
        status: TaskStatus,
    ) -> DomainResult<()> {
        let mut next =
            Self::restore(self.record, fields, status)?.with_assignees(self.assignees.clone());
        next.record = self.record.checked(edit, *self != next)?;
        *self = next;
        Ok(())
    }

    pub fn delete(&mut self, edit: Edit) -> DomainResult<()> {
        self.record.delete(edit, std::iter::empty())
    }

    /// The next revision, for a change of the project it is in.
    pub fn relocate(&mut self, edit: Edit) -> DomainResult<()> {
        self.record = self.record.checked(edit, true)?;
        Ok(())
    }

    pub fn id(&self) -> Uuid {
        self.record.id()
    }
    pub fn record(&self) -> &Record {
        &self.record
    }

    /// For a restored backup, whose history may go on from an earlier one.
    pub fn with_record(self, record: Record) -> Self {
        Self { record, ..self }
    }
    pub fn fields(&self) -> &WorkFields {
        &self.fields
    }
    pub fn status(&self) -> TaskStatus {
        self.status
    }
    /// The accounts working on the item, in ascending order.
    pub fn assignees(&self) -> &[Uuid] {
        &self.assignees
    }

    fn named(record: Record, name: &str) -> DomainResult<Self> {
        Self::new(
            record,
            WorkFields {
                title: name.into(),
                ..Default::default()
            },
        )
    }

    fn set_details(&mut self, edit: Edit, details: TaskDetails) -> DomainResult<()> {
        validate_text("description", &details.description)?;
        self.record.replace(edit, &mut self.fields.details, details)
    }
}

#[derive(Debug)]
pub struct Task {
    header: WorkHeader,
    subtasks: Vec<Subtask>,
}

/// Subtasks are leaves. Checking them off never implicitly completes their parent.
#[derive(Debug)]
pub struct Subtask {
    header: WorkHeader,
}

impl Task {
    pub(crate) fn new(record: Record, name: &str) -> DomainResult<Self> {
        Ok(Self {
            header: WorkHeader::named(record, name)?,
            subtasks: Vec::new(),
        })
    }

    pub fn id(&self) -> Uuid {
        self.header.record.id()
    }

    pub fn record(&self) -> &Record {
        &self.header.record
    }

    pub fn title(&self) -> &str {
        &self.header.fields.title
    }

    pub fn status(&self) -> TaskStatus {
        self.header.status
    }

    pub(crate) fn set_status(&mut self, edit: Edit, status: TaskStatus) -> DomainResult<()> {
        self.header
            .record
            .replace(edit, &mut self.header.status, status)
    }

    pub fn details(&self) -> &TaskDetails {
        &self.header.fields.details
    }

    pub(crate) fn set_details(&mut self, edit: Edit, details: TaskDetails) -> DomainResult<()> {
        self.header.set_details(edit, details)
    }

    /// Includes tombstones for persistence and sync. Progress only counts live steps.
    pub fn subtasks(&self) -> &[Subtask] {
        &self.subtasks
    }

    pub fn progress(&self) -> Progress {
        Progress::count(
            self.subtasks
                .iter()
                .filter(|step| !step.header.record.is_deleted())
                .map(Subtask::status),
        )
    }

    pub(crate) fn add_subtask(
        &mut self,
        edit: Edit,
        record: Record,
        name: &str,
    ) -> DomainResult<Uuid> {
        let step = Subtask {
            header: WorkHeader::named(record, name)?,
        };
        self.header.record = self.header.record.checked(edit, true)?;
        self.subtasks.push(step);
        Ok(record.id())
    }

    pub(crate) fn set_subtask_status(
        &mut self,
        edit: Edit,
        status: TaskStatus,
    ) -> DomainResult<()> {
        let parent = self.header.record;
        let step = self.subtask_mut(edit.id)?;
        let changes_progress = step.header.status().changes_progress(status);
        let next = if changes_progress {
            parent.related(edit)?
        } else {
            parent
        };
        step.header
            .record
            .replace(edit, &mut step.header.status, status)?;
        self.header.record = next;
        Ok(())
    }

    pub(crate) fn remove_subtask(&mut self, edit: Edit) -> DomainResult<()> {
        let next = self.header.record.related(edit)?;
        self.subtask_mut(edit.id)?
            .header
            .record
            .delete(edit, std::iter::empty())?;
        self.header.record = next;
        Ok(())
    }

    pub(crate) fn remove(&mut self, edit: Edit) -> DomainResult<()> {
        self.header.record.delete(
            edit,
            self.subtasks.iter_mut().map(|step| &mut step.header.record),
        )
    }

    pub(crate) fn records_mut(&mut self) -> impl Iterator<Item = &mut Record> {
        std::iter::once(&mut self.header.record)
            .chain(self.subtasks.iter_mut().map(|step| &mut step.header.record))
    }

    pub(crate) fn subtask_mut(&mut self, id: Uuid) -> DomainResult<&mut Subtask> {
        self.subtasks
            .iter_mut()
            .find(|item| item.id() == id)
            .ok_or_else(|| DomainError::not_found("Subtask", id.to_string()))
    }
}

impl Subtask {
    pub fn id(&self) -> Uuid {
        self.header.record.id()
    }

    pub fn record(&self) -> &Record {
        &self.header.record
    }

    pub fn title(&self) -> &str {
        &self.header.fields.title
    }

    pub fn status(&self) -> TaskStatus {
        self.header.status
    }

    pub fn details(&self) -> &TaskDetails {
        &self.header.fields.details
    }

    pub(crate) fn set_details(&mut self, edit: Edit, details: TaskDetails) -> DomainResult<()> {
        self.header.set_details(edit, details)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_edits_validate_before_mutating_and_advance_once() -> DomainResult<()> {
        let mut item = WorkHeader::named(Record::sample(), "Run")?;
        let initial = item.clone();
        let edit = item.record().edit();
        for (title, description) in [("  ", ""), ("Run\0", ""), ("Run", "No\0")] {
            let fields = WorkFields {
                title: title.into(),
                details: TaskDetails {
                    description: description.into(),
                    ..Default::default()
                },
                order: 2,
            };
            assert!(item.update(edit, fields, TaskStatus::Done).is_err());
            assert_eq!(item, initial);
        }
        let fields = WorkFields {
            title: " Sprint ".into(),
            order: u32::MAX,
            ..Default::default()
        };
        item.update(edit, fields.clone(), TaskStatus::Done)?;
        assert_eq!(item.record().revision(), 2);
        assert_eq!(item.fields().title, "Sprint");
        assert!(item.update(edit, fields.clone(), TaskStatus::Done).is_err());
        item.update(item.record().edit(), fields, TaskStatus::Done)?;
        assert_eq!(item.record().revision(), 2);
        Ok(())
    }
}
