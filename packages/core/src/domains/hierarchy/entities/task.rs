use uuid::Uuid;

use crate::domains::hierarchy::entities::title;
use crate::{DomainError, DomainResult, Edit, Record, TaskDetails};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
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

#[derive(Debug)]
pub struct Task {
    record: Record,
    title: String,
    status: TaskStatus,
    details: TaskDetails,
    subtasks: Vec<Subtask>,
}

/// Subtasks are leaves. Checking them off never implicitly completes their parent.
#[derive(Debug)]
pub struct Subtask {
    record: Record,
    title: String,
    status: TaskStatus,
    details: TaskDetails,
}

impl Task {
    pub(crate) fn new(record: Record, name: &str) -> DomainResult<Self> {
        Ok(Self {
            record,
            title: title(name)?,
            status: TaskStatus::Todo,
            details: TaskDetails::default(),
            subtasks: Vec::new(),
        })
    }

    pub fn id(&self) -> Uuid {
        self.record.id()
    }

    pub fn record(&self) -> &Record {
        &self.record
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn status(&self) -> TaskStatus {
        self.status
    }

    pub(crate) fn set_status(&mut self, edit: Edit, status: TaskStatus) -> DomainResult<()> {
        self.record.replace(edit, &mut self.status, status)
    }

    pub fn details(&self) -> &TaskDetails {
        &self.details
    }

    pub(crate) fn set_details(&mut self, edit: Edit, details: TaskDetails) -> DomainResult<()> {
        self.record.replace(edit, &mut self.details, details)
    }

    /// Includes tombstones for persistence and sync. Progress only counts live steps.
    pub fn subtasks(&self) -> &[Subtask] {
        &self.subtasks
    }

    pub fn progress(&self) -> Progress {
        Progress::count(
            self.subtasks
                .iter()
                .filter(|step| !step.record.is_deleted())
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
            record,
            title: title(name)?,
            status: TaskStatus::Todo,
            details: TaskDetails::default(),
        };
        self.record = self.record.checked(edit, true)?;
        self.subtasks.push(step);
        Ok(record.id())
    }

    pub(crate) fn set_subtask_status(
        &mut self,
        edit: Edit,
        status: TaskStatus,
    ) -> DomainResult<()> {
        let parent = self.record;
        let step = self.subtask_mut(edit.id)?;
        let changes_progress = (step.status == TaskStatus::Done) != (status == TaskStatus::Done);
        let next = if changes_progress {
            parent.related(edit)?
        } else {
            parent
        };
        step.record.replace(edit, &mut step.status, status)?;
        self.record = next;
        Ok(())
    }

    pub(crate) fn remove_subtask(&mut self, edit: Edit) -> DomainResult<()> {
        let next = self.record.related(edit)?;
        self.subtask_mut(edit.id)?
            .record
            .delete(edit, std::iter::empty())?;
        self.record = next;
        Ok(())
    }

    pub(crate) fn remove(&mut self, edit: Edit) -> DomainResult<()> {
        self.record
            .delete(edit, self.subtasks.iter_mut().map(|step| &mut step.record))
    }

    pub(crate) fn records_mut(&mut self) -> impl Iterator<Item = &mut Record> {
        std::iter::once(&mut self.record)
            .chain(self.subtasks.iter_mut().map(|step| &mut step.record))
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
        self.record.id()
    }

    pub fn record(&self) -> &Record {
        &self.record
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn status(&self) -> TaskStatus {
        self.status
    }

    pub fn details(&self) -> &TaskDetails {
        &self.details
    }

    pub(crate) fn set_details(&mut self, edit: Edit, details: TaskDetails) -> DomainResult<()> {
        self.record.replace(edit, &mut self.details, details)
    }
}
