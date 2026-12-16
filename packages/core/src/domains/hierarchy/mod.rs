//! A goal groups independent projects. Each project owns its tasks and their leaf subtasks.

mod entities;

pub use crate::domains::hierarchy::entities::{
    Edit, Estimate, Goal, Presentation, Priority, Progress, Project, ProjectCounts, ProjectStatus,
    Record, Schedule, Subtask, Task, TaskDetails, TaskStatus,
};

mod dependencies;
mod repositories;
mod resources;
mod services;

pub use crate::domains::hierarchy::dependencies::{Dependency, DependencyId, DependencyTarget};
pub use crate::domains::hierarchy::repositories::GoalRepository;
pub use crate::domains::hierarchy::resources::{Attachment, AttachmentTarget, Label, LabelScope};
pub use crate::domains::hierarchy::services::GoalService;
