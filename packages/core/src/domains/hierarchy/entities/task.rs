use uuid::Uuid;

use crate::domains::hierarchy::entities::title;
use crate::{DomainError, DomainResult, TaskDetails};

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
    id: Uuid,
    title: String,
    status: TaskStatus,
    details: TaskDetails,
    subtasks: Vec<Subtask>,
}

/// Subtasks are leaves. Checking them off never implicitly completes their parent.
#[derive(Debug)]
pub struct Subtask {
    id: Uuid,
    title: String,
    status: TaskStatus,
    details: TaskDetails,
}

impl Task {
    pub(crate) fn new(name: &str) -> DomainResult<Self> {
        Ok(Self {
            id: Uuid::now_v7(),
            title: title(name)?,
            status: TaskStatus::Todo,
            details: TaskDetails::default(),
            subtasks: Vec::new(),
        })
    }

    pub fn id(&self) -> Uuid {
        self.id
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn status(&self) -> TaskStatus {
        self.status
    }

    pub(crate) fn set_status(&mut self, status: TaskStatus) {
        self.status = status;
    }

    pub fn details(&self) -> &TaskDetails {
        &self.details
    }

    pub(crate) fn set_details(&mut self, details: TaskDetails) {
        self.details = details;
    }

    pub fn subtasks(&self) -> &[Subtask] {
        &self.subtasks
    }

    pub fn progress(&self) -> Progress {
        Progress::count(self.subtasks.iter().map(Subtask::status))
    }

    pub(crate) fn add_subtask(&mut self, name: &str) -> DomainResult<Uuid> {
        let id = Uuid::now_v7();
        self.subtasks.push(Subtask {
            id,
            title: title(name)?,
            status: TaskStatus::Todo,
            details: TaskDetails::default(),
        });
        Ok(id)
    }

    pub(crate) fn subtask_mut(&mut self, id: Uuid) -> DomainResult<&mut Subtask> {
        self.subtasks
            .iter_mut()
            .find(|item| item.id == id)
            .ok_or_else(|| DomainError::not_found("Subtask", id.to_string()))
    }
}

impl Subtask {
    pub fn id(&self) -> Uuid {
        self.id
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn status(&self) -> TaskStatus {
        self.status
    }

    pub(crate) fn set_status(&mut self, status: TaskStatus) {
        self.status = status;
    }

    pub fn details(&self) -> &TaskDetails {
        &self.details
    }

    pub(crate) fn set_details(&mut self, details: TaskDetails) {
        self.details = details;
    }
}
