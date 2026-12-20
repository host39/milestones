//! Domain layer: entities, services, repository ports, and shared errors.
//!
//! Add business domains under `src/domains/<name>/` and re-export them here.
//! See `docs/adr/001-domain-driven-design.md` for the layout and workflow.
//!
//! This crate must not depend on HTTP, database, or logging implementations.

pub mod domains;
pub mod ports;
pub mod shared;

pub use crate::domains::backups::{
    BackupEvent, BackupField, BackupProjects, BackupRank, BackupTombstone, BackupWipLimit,
    MergeDraft, MergePlan,
};
pub use crate::domains::hierarchy::{
    Activity, ActivityAction, ActivitySource, AggregateBy, AggregateField, AggregateGroup, AppLink,
    AppLinks, AssignmentScope, Attachment, AttachmentFields, AttachmentRepository, AttachmentScope,
    AttachmentService, AttachmentTarget, BoardSource, BoardSwimlane, BoardTask, BoardTasks,
    CapturedTasks, ColumnLane, ColumnValue, CommentAccess, CommentScope, Dependency, DependencyId,
    DependencyRepository, DependencyScheduleWarning, DependencyScope, DependencyService,
    DependencyTarget, Edit, Estimate, FieldChange, FieldConversion, FieldImpact, FieldOption,
    FieldPatch, FieldRepository, FieldService, FieldType, FieldValue, FilterClause, Goal,
    GoalFilter, GoalPatch, GoalRepository, GoalService, Iteration, IterationBatch,
    IterationProgress, IterationSchedule, Label, LabelAssignment, LabelFields, LabelPatch,
    LabelRepository, LabelScope, LabelService, LinkApp, LinkChange, MAX_CONVERSION_VALUES,
    MAX_WIP_COLUMNS, MAX_WIP_ITEMS, NewField, NewView, NumberStats, OptionInput, Placement,
    PlanningScope, Presentation, Priority, Progress, Project, ProjectCounts, ProjectField,
    ProjectFields, ProjectFilter, ProjectGrant, ProjectHeader, ProjectPatch, ProjectPredicate,
    ProjectProgressSample, ProjectReader, ProjectRepository, ProjectScope, ProjectService,
    ProjectStatus, ProjectView, Record, RoadmapEdit, RoadmapTask, Schedule, SearchHit, SearchQuery,
    SearchRepository, SearchService, SearchTarget, SharedProject, SharedTask, SharedTaskChange,
    SharedTaskEdit, Subtask, TableGrouping, Task, TaskAssignment, TaskBatch, TaskComment,
    TaskComparison, TaskDateField, TaskDateTest, TaskDetails, TaskFilter, TaskFilterClause,
    TaskFilterError, TaskFilterPredicate, TaskIteration, TaskMove, TaskNameTest, TaskPositions,
    TaskSort, TaskSortField, TaskStatus, TaskValues, VersionedSharedTask, ViewAggregates,
    ViewChange, ViewFilter, ViewLayout, ViewPatch, ViewRepository, ViewService, ViewSort,
    ViewValues, WeightedProgress, WipLane, WipLimit, WorkFields, WorkHeader, WorkParent, WorkPatch,
    WorkRepository, WorkScope, WorkService, search_words, title_key, validate_label_links,
};
// Ports (interfaces implemented by adapters in other crates)
pub use crate::domains::hierarchy::ChangeRepository;
pub use crate::ports::logger::LogLevel;
// Shared errors and types
pub use crate::shared::constants::{DEFAULT_PAGE_OFFSET, DEFAULT_PAGE_SIZE};
pub use crate::shared::errors::{BoxError, Context, DomainError, DomainResult};
pub use crate::shared::types::{
    Environment, PaginatedResult, PaginationOptions, SortDirection, SortOptions,
};
