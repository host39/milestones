mod goal;
mod planning;
mod project;
mod record;
mod task;

pub use crate::domains::hierarchy::entities::goal::{Goal, ProjectCounts};
pub use crate::domains::hierarchy::entities::planning::{
    Estimate, Presentation, Priority, Schedule, TaskDetails,
};
pub use crate::domains::hierarchy::entities::project::{Project, ProjectStatus};
pub use crate::domains::hierarchy::entities::record::{Edit, Record};
pub use crate::domains::hierarchy::entities::task::{Progress, Subtask, Task, TaskStatus};
use crate::{DomainError, DomainResult};

fn title(value: &str) -> DomainResult<String> {
    let value = value.trim();
    if value.is_empty() || value.chars().count() > 160 {
        return Err(
            DomainError::validation("Enter a title of 1 to 160 characters.").with_field("title"),
        );
    }
    Ok(value.to_owned())
}
