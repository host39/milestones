//! Domain layer: entities, services, repository ports, and shared errors.
//!
//! Add business domains under `src/domains/<name>/` and re-export them here.
//! See `docs/adr/001-domain-driven-design.md` for the layout and workflow.
//!
//! This crate must not depend on HTTP, database, or logging implementations.

pub mod clock;
pub mod domains;
pub mod ports;
pub mod shared;

pub use crate::domains::assistant::{AssistantReply, AssistantReplyRepository, RETAINED_REPLIES};
pub use crate::domains::backups::{
    BackupEvent, BackupField, BackupProjects, BackupRank, BackupTombstone, BackupWipLimit,
    MAX_BACKUP_ATTACHMENTS, MAX_BACKUP_DATA_BYTES, MAX_BACKUP_ROWS, MergeDraft, MergePlan,
};
pub use crate::domains::hierarchy::{
    Activity, ActivityAction, ActivitySource, AggregateBy, AggregateField, AggregateGroup, AppLink,
    AppLinks, AssigneeTest, Attachment, AttachmentFields, AttachmentRepository, AttachmentScope,
    AttachmentService, AttachmentTarget, BoardSource, BoardSwimlane, BoardTask, BoardTasks,
    CapturedTasks, ColumnLane, ColumnValue, CommentScope, CopyPlan, Dependency, DependencyId,
    DependencyRepository, DependencyScheduleWarning, DependencyScope, DependencyService,
    DependencyTarget, Edit, Estimate, FieldChange, FieldConversion, FieldImpact, FieldOption,
    FieldPatch, FieldRepository, FieldService, FieldType, FieldValue, FilterClause, Goal,
    GoalFilter, GoalPatch, GoalRepository, GoalService, Iteration, IterationBatch,
    IterationProgress, IterationSchedule, Label, LabelAssignment, LabelFields, LabelPatch,
    LabelRepository, LabelScope, LabelService, LinkApp, LinkChange, MAX_ASSIGNEES,
    MAX_CONVERSION_VALUES, MAX_WIP_COLUMNS, MAX_WIP_ITEMS, MissingWipLimit, NewField, NewView,
    NumberStats, NumberSum, OpenTaskFilter, OptionInput, Placement, PlanningScope, Presentation,
    Priority, Progress, Project, ProjectCopy, ProjectCounts, ProjectField, ProjectFields,
    ProjectFilter, ProjectHeader, ProjectPatch, ProjectPredicate, ProjectProgress,
    ProjectProgressSample, ProjectRepository, ProjectScope, ProjectService, ProjectStatus,
    ProjectView, Record, RoadmapEdit, RoadmapTask, Schedule, SearchHit, SearchQuery,
    SearchRepository, SearchService, SearchTarget, SortDirection, Subtask, TableGrouping, Task,
    TaskBatch, TaskComment, TaskComparison, TaskDateField, TaskDateTest, TaskDetails, TaskFilter,
    TaskFilterClause, TaskFilterError, TaskFilterPredicate, TaskIteration, TaskMove, TaskNameTest,
    TaskPositions, TaskSort, TaskSortField, TaskStatus, TaskValues, ViewAggregates, ViewChange,
    ViewFilter, ViewLayout, ViewPatch, ViewRepository, ViewService, ViewSort, ViewValues,
    WeightedProgress, WipLane, WipLimit, WorkFields, WorkHeader, WorkParent, WorkPatch,
    WorkRepository, WorkScope, WorkService, cell_number, cell_text, require_active, search_words,
    stale, title_key, validate_create, validate_label_links, validate_save,
};
pub use crate::domains::notifications::{
    NOTIFICATION_DAYS, Notification, NotificationKind, NotificationRepository, NotificationSettings,
};
pub use crate::domains::sharing::{
    Access, Invitation, MAX_INVITED_AS, MAX_MEMBERS, Member, NewMember, Role, ShareRepository,
    Shared, SharedItem, SharingService,
};
pub use crate::domains::status_updates::{
    StatusUpdate, StatusUpdateFields, StatusUpdateRepository, StatusUpdateService, UpdateState,
};
// Ports (interfaces implemented by adapters in other crates)
pub use crate::domains::hierarchy::ChangeRepository;
pub use crate::ports::logger::LogLevel;
// Shared errors and types
pub use crate::shared::constants::DEFAULT_PAGE_SIZE;
pub use crate::shared::errors::{BoxError, Context, DomainError, DomainResult};
pub use crate::shared::text::{mentions, message};
pub use crate::shared::types::{Environment, PaginatedResult, PaginationOptions};
