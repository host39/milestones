//! A goal groups independent projects. Each project owns its tasks and their leaf subtasks.

mod entities;

pub use crate::domains::hierarchy::entities::{
    Edit, Estimate, Goal, Presentation, Priority, Progress, Project, ProjectCounts, ProjectStatus,
    Record, Schedule, Subtask, Task, TaskDetails, TaskStatus,
};
