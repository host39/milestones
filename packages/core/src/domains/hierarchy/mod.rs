//! A goal groups independent projects. Each project owns its tasks and their leaf subtasks.

mod entities;

pub use crate::domains::hierarchy::entities::{
    Estimate, Goal, Presentation, Priority, Progress, Project, ProjectCounts, ProjectStatus,
    Schedule, Subtask, Task, TaskDetails, TaskStatus,
};
