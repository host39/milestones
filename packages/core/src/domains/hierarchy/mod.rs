//! A goal groups independent projects. Each project owns its tasks and their leaf subtasks.

mod entities;

pub use crate::domains::hierarchy::entities::{
    Activity, ActivityAction, ActivitySource, AppLink, AppLinks, BoardSource, BoardSwimlane,
    BoardTask, BoardTasks, CapturedTasks, ColumnLane, ColumnValue, Edit, Estimate, FieldChange,
    FieldConversion, FieldImpact, FieldOption, FieldPatch, FieldType, FieldValue, Goal, Iteration,
    IterationBatch, IterationProgress, IterationSchedule, LinkApp, LinkChange,
    MAX_CONVERSION_VALUES, MAX_WIP_COLUMNS, MAX_WIP_ITEMS, MissingWipLimit, NewField, NewView,
    OptionInput, Placement, Presentation, Priority, Progress, Project, ProjectCounts, ProjectField,
    ProjectFields, ProjectHeader, ProjectStatus, ProjectView, Record, RoadmapEdit, RoadmapTask,
    Schedule, Subtask, TableGrouping, Task, TaskDetails, TaskMove, TaskPositions, TaskStatus,
    TaskValues, ViewChange, ViewLayout, ViewPatch, ViewValues, WeightedProgress, WipLane, WipLimit,
    WorkFields, WorkHeader, WorkParent, cell_number, cell_text, stale, validate_create,
    validate_save,
};

mod aggregates;
mod dependencies;
mod filter;
mod repositories;
mod resources;
mod search;
mod services;
mod sort;

pub use crate::domains::hierarchy::search::{SearchHit, SearchQuery, SearchTarget, search_words};

pub use crate::domains::hierarchy::sort::{
    SortDirection, TaskSort, TaskSortField, ViewSort, title_key,
};

pub use crate::domains::hierarchy::aggregates::{
    AggregateBy, AggregateField, AggregateGroup, NumberStats, NumberSum, ViewAggregates,
};
pub use crate::domains::hierarchy::dependencies::{
    Dependency, DependencyId, DependencyScheduleWarning, DependencyScope, DependencyTarget,
};
pub use crate::domains::hierarchy::filter::{
    AssigneeTest, FilterClause, GoalFilter, ProjectFilter, ProjectPredicate, TaskComparison,
    TaskDateField, TaskDateTest, TaskFilter, TaskFilterClause, TaskFilterError,
    TaskFilterPredicate, TaskIteration, TaskNameTest, ViewFilter,
};
pub use crate::domains::hierarchy::repositories::{
    AttachmentRepository, ChangeRepository, CommentScope, DependencyRepository, FieldRepository,
    GoalRepository, LabelRepository, OpenTaskFilter, PlanningScope, ProjectProgress,
    ProjectProgressSample, ProjectRepository, ProjectScope, SearchRepository, TaskComment,
    ViewRepository, WorkRepository,
};
pub use crate::domains::hierarchy::resources::{
    Attachment, AttachmentFields, AttachmentScope, AttachmentTarget, Label, LabelAssignment,
    LabelFields, LabelScope, WorkScope, validate_label_links,
};
pub use crate::domains::hierarchy::services::{
    AttachmentService, CopyPlan, DependencyService, FieldService, GoalPatch, GoalService,
    LabelPatch, LabelService, MAX_ASSIGNEES, MAX_PLANNING_TEXT_BYTES, ProjectCopy, ProjectPatch,
    ProjectService, SearchService, TaskBatch, ViewService, WorkPatch, WorkService, require_active,
};
