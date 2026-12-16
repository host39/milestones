//! A goal groups independent projects. Each project owns its tasks and their leaf subtasks.

mod entities;

pub use crate::domains::hierarchy::entities::{
    Edit, Estimate, Goal, Presentation, Priority, Progress, Project, ProjectCounts, ProjectFields,
    ProjectHeader, ProjectStatus, Record, Schedule, Subtask, Task, TaskDetails, TaskStatus,
    WeightedProgress, WorkFields, WorkHeader, WorkParent,
};

mod dependencies;
mod repositories;
mod resources;
mod services;

pub use crate::domains::hierarchy::dependencies::{
    Dependency, DependencyId, DependencyScope, DependencyTarget,
};
pub use crate::domains::hierarchy::repositories::{
    AttachmentRepository, DependencyRepository, GoalRepository, LabelRepository, ProjectRepository,
    ProjectScope, WorkRepository,
};
pub use crate::domains::hierarchy::resources::{
    Attachment, AttachmentFields, AttachmentTarget, Label, LabelAssignment, LabelFields,
    LabelScope, WorkScope,
};
pub use crate::domains::hierarchy::services::{
    AttachmentService, DependencyService, GoalPatch, GoalService, LabelPatch, LabelService,
    ProjectPatch, ProjectService, WorkPatch, WorkService,
};
