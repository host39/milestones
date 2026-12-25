//! Transport contracts: request and response DTOs shared by the API and the web app.
//!
//! - The API serializes these types and documents them in OpenAPI (`utoipa::ToSchema`).
//! - `cargo test -p milestones-contracts` exports TypeScript bindings to `ts/generated/`, which the
//!   Zod schemas in `ts/index.ts` must satisfy. Run `make contracts` after changing a type.
//!
//! JSON fields are camelCase on the wire. This crate must not depend on core, database, or
//! HTTP framework crates.

pub mod activity;
pub mod aggregates;
pub mod attachment;
pub mod audit;
pub mod backup;
pub mod changes;
pub mod comment;
pub mod dependency;
pub mod envelopes;
pub mod error;
mod fields;
pub mod goal;
pub mod health;
pub mod job;
pub mod label;
pub mod link;
pub mod mcp;
pub mod notification;
pub mod object;
pub mod progress;
pub mod project;
pub mod project_field;
pub mod provider;
pub mod sealed;
pub mod search;
pub mod sharing;
pub mod status_update;
pub mod task;
pub mod view;

pub use crate::activity::{ActivityActionDto, ActivityDto, ActivitySourceDto};
pub use crate::aggregates::{
    AggregateGroupDto, IterationProgressDto, NumberStatsDto, ViewAggregatesDto,
};
pub use crate::attachment::{AttachmentDto, PatchAttachmentRequest};
pub use crate::audit::{AuditEntryDto, AuditEventDto, AuditOutcomeDto};
pub use crate::backup::{
    BackupDto, BackupPasswordRequest, BackupPreviewDto, BackupStatusDto, ExportRequest,
};
pub use crate::changes::ChangesDto;
pub use crate::comment::{CreateTaskCommentRequest, TaskCommentDto};
pub use crate::dependency::{
    DependencyDto, DependencyEndpoint, DependencyKind, DependencyPath, DependencyRequest,
    DependencyScheduleWarningDto,
};
pub use crate::envelopes::{DetailsResponse, ListResponse};
pub use crate::error::ErrorResponse;
pub use crate::goal::{CreateGoalRequest, GoalDto, PatchGoalRequest};
pub use crate::health::{HealthResponse, ReadyResponse, RootResponse};
pub use crate::job::JobDto;
pub use crate::label::{
    AssignLabelRequest, CreateLabelRequest, LabelAssignmentDto, LabelDto, PatchLabelRequest,
};
pub use crate::link::{AppLinkDto, LinkAppDto};
pub use crate::mcp::{McpActionDto, McpOutcomeDto, McpSettingsDto, McpUndoDto};
pub use crate::notification::{
    MarkNotificationRequest, NotificationDto, NotificationKindDto, NotificationSettingsDto,
};
pub use crate::progress::{
    ProgressDto, ProjectCountsDto, ProjectProgressDto, ProjectProgressSampleDto,
    WeightedProgressDto,
};
pub use crate::project::{
    CopyProjectRequest, CreateProjectRequest, PatchProjectRequest, ProjectDto, ProjectStatusDto,
};
pub use crate::project_field::{
    AppendIterationsRequest, ConvertFieldRequest, CreateFieldRequest, DeleteFieldRequest, FieldDto,
    FieldImpactDto, FieldOptionDto, FieldOptionInput, FieldOptionsDto, FieldTypeDto, FieldValueDto,
    IterationBatchDto, IterationCadenceDto, IterationDto, IterationScheduleDto, PatchFieldRequest,
    ReplaceFieldOptionsRequest, UpdateIterationRequest,
};
pub use crate::provider::{
    AssistantReplyDto, ProjectAssistantPreference, ProviderChatRequest, ProviderContextChatRequest,
    ProviderContextDto, ProviderContextKind, ProviderDto, ProviderGoalChatRequest,
    ProviderProjectChatRequest, ProviderTaskChatRequest, ProviderViewChatRequest,
    SaveAssistantReply,
};
pub use crate::sealed::EncryptionDto;
pub use crate::search::SearchHitDto;
pub use crate::sharing::{
    InvitationDto, InviteMemberRequest, MemberDto, MemberRoleRequest, RoleDto, SetAssigneesRequest,
    SharedDto, SharedGoalDto, SharedKindDto, SharedProjectDto, UnavailableShareDto,
};
pub use crate::status_update::{SaveStatusUpdateRequest, StatusUpdateDto, UpdateStateDto};
pub use crate::task::{
    CreateTaskRequest, PatchTaskRequest, PatchTasksRequest, PriorityDto, RelocateTaskRequest,
    TaskDto, TaskStatusDto, TaskTargetDto,
};
pub use crate::view::{
    BoardColumnValueDto, BoardSourceDto, BoardSwimlaneDto, BoardTaskDto, BoardTasksDto,
    CreateViewRequest, MoveBoardTaskRequest, MoveTaskRequest, PatchViewRequest,
    ReplaceWipLimitsRequest, RoadmapDatesDto, RoadmapTaskDto, SortDirectionDto, TableGroupingDto,
    TaskSortDto, TaskSortFieldDto, TaskValuesDto, ViewDto, ViewLayoutDto, ViewValuesDto,
    WipLaneDto, WipLimitDto, WipStatusDto,
};
