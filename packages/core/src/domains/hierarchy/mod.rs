//! A goal groups independent projects. Each project owns its tasks and their leaf subtasks.

mod entities;

pub use crate::domains::hierarchy::entities::{
    Goal, Progress, Project, ProjectCounts, ProjectStatus, Subtask, Task, TaskStatus,
};
