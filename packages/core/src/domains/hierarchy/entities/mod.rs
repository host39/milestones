mod activity;
mod conversion;
mod field;
mod goal;
mod iteration;
mod link;
mod options;
mod order;
mod planning;
mod project;
mod record;
mod task;
mod view;
mod wip;

pub use crate::domains::hierarchy::entities::activity::{Activity, ActivityAction, ActivitySource};
pub use crate::domains::hierarchy::entities::conversion::{
    CapturedTasks, FieldConversion, MAX_CONVERSION_VALUES,
};
pub use crate::domains::hierarchy::entities::field::{
    FieldChange, FieldImpact, FieldPatch, FieldType, FieldValue, NewField, ProjectField,
    cell_number, cell_text,
};
pub use crate::domains::hierarchy::entities::goal::{Goal, ProjectCounts};
pub use crate::domains::hierarchy::entities::iteration::{
    Iteration, IterationBatch, IterationProgress, IterationSchedule,
};
pub use crate::domains::hierarchy::entities::link::{AppLink, AppLinks, LinkApp, LinkChange};
pub use crate::domains::hierarchy::entities::options::{FieldOption, OptionInput};
pub use crate::domains::hierarchy::entities::order::{
    BoardSource, BoardTask, BoardTasks, ColumnLane, ColumnValue, Placement, RoadmapEdit,
    RoadmapTask, TaskMove, TaskPositions,
};
pub use crate::domains::hierarchy::entities::planning::{
    Estimate, Presentation, Priority, Schedule, TaskDetails,
};
pub use crate::domains::hierarchy::entities::project::{
    Project, ProjectFields, ProjectHeader, ProjectStatus, WeightedProgress,
};
pub use crate::domains::hierarchy::entities::record::{
    Edit, Record, stale, validate_create, validate_save,
};
pub use crate::domains::hierarchy::entities::task::{
    Progress, Subtask, Task, TaskStatus, WorkFields, WorkHeader, WorkParent,
};
pub use crate::domains::hierarchy::entities::view::{
    BoardSwimlane, NewView, ProjectView, TableGrouping, TaskValues, ViewChange, ViewLayout,
    ViewPatch, ViewValues,
};
pub use crate::domains::hierarchy::entities::wip::{
    MAX_WIP_COLUMNS, MAX_WIP_ITEMS, MissingWipLimit, WipLane, WipLimit,
};
use crate::{DomainError, DomainResult};

const MAX_TITLE_LENGTH: usize = 160;

fn title(value: &str) -> DomainResult<String> {
    let value = value.trim();
    if value.is_empty() || value.chars().count() > MAX_TITLE_LENGTH {
        return Err(
            DomainError::validation("Enter a title of 1 to 160 characters.").with_field("title"),
        );
    }
    Ok(value.to_owned())
}

pub(super) fn validate_text(field: &str, text: &str) -> DomainResult<()> {
    if text.contains('\0') {
        return Err(
            DomainError::validation("Remove null characters from the text.").with_field(field),
        );
    }
    Ok(())
}

fn validate_presentation(presentation: &Presentation) -> DomainResult<()> {
    validate_text("description", &presentation.description)?;
    validate_text("icon", &presentation.icon)
}
