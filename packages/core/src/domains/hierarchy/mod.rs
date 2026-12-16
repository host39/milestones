//! A goal groups independent projects. Each project owns its tasks and their leaf subtasks.

mod entities;

pub use crate::domains::hierarchy::entities::{
    Edit, Estimate, Goal, Presentation, Priority, Progress, Project, ProjectCounts, ProjectFields,
    ProjectHeader, ProjectStatus, Record, Schedule, Subtask, Task, TaskDetails, TaskStatus,
    WorkFields, WorkHeader, WorkParent,
};

mod dependencies;
mod repositories;
mod resources;
mod services;

pub use crate::domains::hierarchy::dependencies::{Dependency, DependencyId, DependencyTarget};
pub use crate::domains::hierarchy::repositories::{
    AttachmentRepository, GoalRepository, ProjectRepository, ProjectScope, WorkRepository,
};
pub use crate::domains::hierarchy::resources::{
    Attachment, AttachmentFields, AttachmentScope, AttachmentTarget, Label, LabelScope,
};
pub use crate::domains::hierarchy::services::{
    AttachmentService, GoalService, ProjectService, WorkService,
};
