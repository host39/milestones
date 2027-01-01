// Zod schemas for the API contracts. The Rust structs in `packages/contracts/src/` are the source
// of truth: `make contracts` regenerates the types in `ts/generated/`, and each schema below must
// satisfy its generated type, so drift fails `pnpm type-check`.

import type { ActivityDto } from "@contracts/generated/ActivityDto";
import type { AggregateGroupDto } from "@contracts/generated/AggregateGroupDto";
import type { AppendIterationsRequest } from "@contracts/generated/AppendIterationsRequest";
import type { AppLinkDto } from "@contracts/generated/AppLinkDto";
import type { AssignLabelRequest } from "@contracts/generated/AssignLabelRequest";
import type { AttachmentDto } from "@contracts/generated/AttachmentDto";
import type { BackupPasswordRequest } from "@contracts/generated/BackupPasswordRequest";
import type { BackupPreviewDto } from "@contracts/generated/BackupPreviewDto";

export type { AssistantReplyDto } from "@contracts/generated/AssistantReplyDto";
export type { RelocateTaskRequest } from "@contracts/generated/RelocateTaskRequest";
export type { SaveAssistantReply } from "@contracts/generated/SaveAssistantReply";

import type { AssistantReplyDto } from "@contracts/generated/AssistantReplyDto";
import type { BoardTaskDto } from "@contracts/generated/BoardTaskDto";
import type { BoardTasksDto } from "@contracts/generated/BoardTasksDto";
import type { ConvertFieldRequest } from "@contracts/generated/ConvertFieldRequest";
import type { CopyProjectRequest } from "@contracts/generated/CopyProjectRequest";
import type { CreateFieldRequest } from "@contracts/generated/CreateFieldRequest";
import type { CreateGoalRequest } from "@contracts/generated/CreateGoalRequest";
import type { CreateLabelRequest } from "@contracts/generated/CreateLabelRequest";
import type { CreateProjectRequest } from "@contracts/generated/CreateProjectRequest";
import type { CreateTaskCommentRequest } from "@contracts/generated/CreateTaskCommentRequest";
import type { CreateTaskRequest } from "@contracts/generated/CreateTaskRequest";
import type { CreateViewRequest } from "@contracts/generated/CreateViewRequest";
import type { DeleteFieldRequest } from "@contracts/generated/DeleteFieldRequest";
import type { DependencyDto } from "@contracts/generated/DependencyDto";
import type { DependencyEndpoint } from "@contracts/generated/DependencyEndpoint";
import type { DependencyPath } from "@contracts/generated/DependencyPath";
import type { DependencyRequest } from "@contracts/generated/DependencyRequest";
import type { EncryptionDto } from "@contracts/generated/EncryptionDto";
import type { EnvelopeDto } from "@contracts/generated/EnvelopeDto";
import type { ErrorResponse } from "@contracts/generated/ErrorResponse";
import type { ExportRequest } from "@contracts/generated/ExportRequest";
import type { FieldDto } from "@contracts/generated/FieldDto";
import type { FieldImpactDto } from "@contracts/generated/FieldImpactDto";
import type { FieldOptionDto } from "@contracts/generated/FieldOptionDto";
import type { FieldOptionInput } from "@contracts/generated/FieldOptionInput";
import type { FieldOptionsDto } from "@contracts/generated/FieldOptionsDto";
import type { FieldValueDto } from "@contracts/generated/FieldValueDto";
import type { GoalDto } from "@contracts/generated/GoalDto";
import type { HealthResponse } from "@contracts/generated/HealthResponse";
import type { InvitationDto } from "@contracts/generated/InvitationDto";
import type { InviteMemberRequest } from "@contracts/generated/InviteMemberRequest";
import type { IterationBatchDto } from "@contracts/generated/IterationBatchDto";
import type { IterationCadenceDto } from "@contracts/generated/IterationCadenceDto";
import type { IterationDto } from "@contracts/generated/IterationDto";
import type { IterationProgressDto } from "@contracts/generated/IterationProgressDto";
import type { IterationScheduleDto } from "@contracts/generated/IterationScheduleDto";
import type { LabelAssignmentDto } from "@contracts/generated/LabelAssignmentDto";
import type { LabelDto } from "@contracts/generated/LabelDto";
import type { MarkNotificationRequest } from "@contracts/generated/MarkNotificationRequest";
import type { McpActionDto } from "@contracts/generated/McpActionDto";
import type { McpSettingsDto } from "@contracts/generated/McpSettingsDto";
import type { McpUndoDto } from "@contracts/generated/McpUndoDto";
import type { MemberDto } from "@contracts/generated/MemberDto";
import type { MemberRoleRequest } from "@contracts/generated/MemberRoleRequest";
import type { MoveBoardTaskRequest } from "@contracts/generated/MoveBoardTaskRequest";
import type { MoveTaskRequest } from "@contracts/generated/MoveTaskRequest";
import type { NotificationDto } from "@contracts/generated/NotificationDto";
import type { NotificationSettingsDto } from "@contracts/generated/NotificationSettingsDto";
import type { NumberStatsDto } from "@contracts/generated/NumberStatsDto";
import type { PatchAttachmentRequest } from "@contracts/generated/PatchAttachmentRequest";
import type { PatchFieldRequest } from "@contracts/generated/PatchFieldRequest";
import type { PatchGoalRequest } from "@contracts/generated/PatchGoalRequest";
import type { PatchLabelRequest } from "@contracts/generated/PatchLabelRequest";
import type { PatchProjectRequest } from "@contracts/generated/PatchProjectRequest";
import type { PatchTaskRequest } from "@contracts/generated/PatchTaskRequest";
import type { PatchTasksRequest } from "@contracts/generated/PatchTasksRequest";
import type { PatchViewRequest } from "@contracts/generated/PatchViewRequest";
import type { ProgressDto } from "@contracts/generated/ProgressDto";
import type { ProjectAssistantPreference } from "@contracts/generated/ProjectAssistantPreference";
import type { ProjectCountsDto } from "@contracts/generated/ProjectCountsDto";
import type { ProjectDto } from "@contracts/generated/ProjectDto";
import type { ProjectProgressDto } from "@contracts/generated/ProjectProgressDto";
import type { ProjectProgressSampleDto } from "@contracts/generated/ProjectProgressSampleDto";
import type { ProviderChatRequest } from "@contracts/generated/ProviderChatRequest";
import type { ProviderDto } from "@contracts/generated/ProviderDto";
import type { ProviderGoalChatRequest } from "@contracts/generated/ProviderGoalChatRequest";
import type { ProviderProjectChatRequest } from "@contracts/generated/ProviderProjectChatRequest";
import type { ProviderTaskChatRequest } from "@contracts/generated/ProviderTaskChatRequest";
import type { ProviderViewChatRequest } from "@contracts/generated/ProviderViewChatRequest";
import type { ReadRecordsRequest } from "@contracts/generated/ReadRecordsRequest";
import type { ReadyResponse } from "@contracts/generated/ReadyResponse";
import type { RecordPositionDto } from "@contracts/generated/RecordPositionDto";
import type { RelocateTaskRequest } from "@contracts/generated/RelocateTaskRequest";
import type { ReplaceFieldOptionsRequest } from "@contracts/generated/ReplaceFieldOptionsRequest";
import type { ReplaceWipLimitsRequest } from "@contracts/generated/ReplaceWipLimitsRequest";
import type { RoadmapDatesDto } from "@contracts/generated/RoadmapDatesDto";
import type { RoadmapTaskDto } from "@contracts/generated/RoadmapTaskDto";
import type { RootResponse } from "@contracts/generated/RootResponse";
import type { SaveAssistantReply } from "@contracts/generated/SaveAssistantReply";
import type { SaveStatusUpdateRequest } from "@contracts/generated/SaveStatusUpdateRequest";
import type { SealedRecordDto } from "@contracts/generated/SealedRecordDto";
import type { SearchHitDto } from "@contracts/generated/SearchHitDto";
import type { SetAssigneesRequest } from "@contracts/generated/SetAssigneesRequest";
import type { SharedDto } from "@contracts/generated/SharedDto";
import type { SharedGoalDto } from "@contracts/generated/SharedGoalDto";
import type { SharedProjectDto } from "@contracts/generated/SharedProjectDto";
import type { SpaceRecordsDto } from "@contracts/generated/SpaceRecordsDto";
import type { StatusUpdateDto } from "@contracts/generated/StatusUpdateDto";
import type { TaskCommentDto } from "@contracts/generated/TaskCommentDto";
import type { TaskDto } from "@contracts/generated/TaskDto";
import type { TaskValuesDto } from "@contracts/generated/TaskValuesDto";
import type { UnavailableShareDto } from "@contracts/generated/UnavailableShareDto";
import type { UpdateIterationRequest } from "@contracts/generated/UpdateIterationRequest";
import type { ViewAggregatesDto } from "@contracts/generated/ViewAggregatesDto";
import type { ViewDto } from "@contracts/generated/ViewDto";
import type { ViewValuesDto } from "@contracts/generated/ViewValuesDto";
import type { WeightedProgressDto } from "@contracts/generated/WeightedProgressDto";
import type { WipStatusDto } from "@contracts/generated/WipStatusDto";
import { z } from "zod";

export type { ActivityDto } from "@contracts/generated/ActivityDto";
export type { AggregateGroupDto } from "@contracts/generated/AggregateGroupDto";
export type { AppendIterationsRequest } from "@contracts/generated/AppendIterationsRequest";
export type { AppLinkDto } from "@contracts/generated/AppLinkDto";
export type { AssignLabelRequest } from "@contracts/generated/AssignLabelRequest";
export type { AttachmentDto } from "@contracts/generated/AttachmentDto";
export type { BackupPasswordRequest } from "@contracts/generated/BackupPasswordRequest";
export type { BackupPreviewDto } from "@contracts/generated/BackupPreviewDto";
export type { BoardSwimlaneDto } from "@contracts/generated/BoardSwimlaneDto";
export type { BoardTaskDto } from "@contracts/generated/BoardTaskDto";
export type { BoardTasksDto } from "@contracts/generated/BoardTasksDto";
export type { ConvertFieldRequest } from "@contracts/generated/ConvertFieldRequest";
export type { CopyProjectRequest } from "@contracts/generated/CopyProjectRequest";
export type { CreateFieldRequest } from "@contracts/generated/CreateFieldRequest";
export type { CreateGoalRequest } from "@contracts/generated/CreateGoalRequest";
export type { CreateLabelRequest } from "@contracts/generated/CreateLabelRequest";
export type { CreateProjectRequest } from "@contracts/generated/CreateProjectRequest";
export type { CreateTaskCommentRequest } from "@contracts/generated/CreateTaskCommentRequest";
export type { CreateTaskRequest } from "@contracts/generated/CreateTaskRequest";
export type { CreateViewRequest } from "@contracts/generated/CreateViewRequest";
export type { DeleteFieldRequest } from "@contracts/generated/DeleteFieldRequest";
export type { DependencyDto } from "@contracts/generated/DependencyDto";
export type { DependencyEndpoint } from "@contracts/generated/DependencyEndpoint";
export type { DependencyKind } from "@contracts/generated/DependencyKind";
export type { DependencyPath } from "@contracts/generated/DependencyPath";
export type { DependencyRequest } from "@contracts/generated/DependencyRequest";
export type { DetailsResponse } from "@contracts/generated/DetailsResponse";
export type { EncryptionDto } from "@contracts/generated/EncryptionDto";
export type { ErrorResponse } from "@contracts/generated/ErrorResponse";
export type { ExportRequest } from "@contracts/generated/ExportRequest";
export type { FieldDto } from "@contracts/generated/FieldDto";
export type { FieldImpactDto } from "@contracts/generated/FieldImpactDto";
export type { FieldOptionDto } from "@contracts/generated/FieldOptionDto";
export type { FieldOptionInput } from "@contracts/generated/FieldOptionInput";
export type { FieldOptionsDto } from "@contracts/generated/FieldOptionsDto";
export type { FieldValueDto } from "@contracts/generated/FieldValueDto";
export type { GoalDto } from "@contracts/generated/GoalDto";
export type { HealthResponse } from "@contracts/generated/HealthResponse";
export type { InvitationDto } from "@contracts/generated/InvitationDto";
export type { InviteMemberRequest } from "@contracts/generated/InviteMemberRequest";
export type { IterationBatchDto } from "@contracts/generated/IterationBatchDto";
export type { IterationCadenceDto } from "@contracts/generated/IterationCadenceDto";
export type { IterationDto } from "@contracts/generated/IterationDto";
export type { IterationProgressDto } from "@contracts/generated/IterationProgressDto";
export type { IterationScheduleDto } from "@contracts/generated/IterationScheduleDto";
export type { LabelAssignmentDto } from "@contracts/generated/LabelAssignmentDto";
export type { LabelDto } from "@contracts/generated/LabelDto";
export type { LinkAppDto } from "@contracts/generated/LinkAppDto";
export type { ListResponse } from "@contracts/generated/ListResponse";
export type { MarkNotificationRequest } from "@contracts/generated/MarkNotificationRequest";
export type { McpActionDto } from "@contracts/generated/McpActionDto";
export type { McpSettingsDto } from "@contracts/generated/McpSettingsDto";
export type { McpUndoDto } from "@contracts/generated/McpUndoDto";
export type { MemberDto } from "@contracts/generated/MemberDto";
export type { MemberRoleRequest } from "@contracts/generated/MemberRoleRequest";
export type { MoveBoardTaskRequest } from "@contracts/generated/MoveBoardTaskRequest";
export type { MoveTaskRequest } from "@contracts/generated/MoveTaskRequest";
export type { NotificationDto } from "@contracts/generated/NotificationDto";
export type { NotificationSettingsDto } from "@contracts/generated/NotificationSettingsDto";
export type { NumberStatsDto } from "@contracts/generated/NumberStatsDto";
export type { PatchAttachmentRequest } from "@contracts/generated/PatchAttachmentRequest";
export type { PatchFieldRequest } from "@contracts/generated/PatchFieldRequest";
export type { PatchGoalRequest } from "@contracts/generated/PatchGoalRequest";
export type { PatchLabelRequest } from "@contracts/generated/PatchLabelRequest";
export type { PatchProjectRequest } from "@contracts/generated/PatchProjectRequest";
export type { PatchTaskRequest } from "@contracts/generated/PatchTaskRequest";
export type { PatchTasksRequest } from "@contracts/generated/PatchTasksRequest";
export type { PatchViewRequest } from "@contracts/generated/PatchViewRequest";
export type { PriorityDto } from "@contracts/generated/PriorityDto";
export type { ProgressDto } from "@contracts/generated/ProgressDto";
export type { ProjectAssistantPreference } from "@contracts/generated/ProjectAssistantPreference";
export type { ProjectCountsDto } from "@contracts/generated/ProjectCountsDto";
export type { ProjectDto } from "@contracts/generated/ProjectDto";
export type { ProjectProgressDto } from "@contracts/generated/ProjectProgressDto";
export type { ProjectProgressSampleDto } from "@contracts/generated/ProjectProgressSampleDto";
export type { ProjectStatusDto } from "@contracts/generated/ProjectStatusDto";
export type { ProviderChatRequest } from "@contracts/generated/ProviderChatRequest";
export type { ProviderDto } from "@contracts/generated/ProviderDto";
export type { ProviderGoalChatRequest } from "@contracts/generated/ProviderGoalChatRequest";
export type { ProviderProjectChatRequest } from "@contracts/generated/ProviderProjectChatRequest";
export type { ProviderTaskChatRequest } from "@contracts/generated/ProviderTaskChatRequest";
export type { ProviderViewChatRequest } from "@contracts/generated/ProviderViewChatRequest";
export type { ReadyResponse } from "@contracts/generated/ReadyResponse";
export type { ReplaceFieldOptionsRequest } from "@contracts/generated/ReplaceFieldOptionsRequest";
export type { ReplaceWipLimitsRequest } from "@contracts/generated/ReplaceWipLimitsRequest";
export type { RoadmapDatesDto } from "@contracts/generated/RoadmapDatesDto";
export type { RoadmapTaskDto } from "@contracts/generated/RoadmapTaskDto";
export type { RoleDto } from "@contracts/generated/RoleDto";
export type { RootResponse } from "@contracts/generated/RootResponse";
export type { SaveStatusUpdateRequest } from "@contracts/generated/SaveStatusUpdateRequest";
export type { SearchHitDto } from "@contracts/generated/SearchHitDto";
export type { SetAssigneesRequest } from "@contracts/generated/SetAssigneesRequest";
export type { SharedDto } from "@contracts/generated/SharedDto";
export type { SharedGoalDto } from "@contracts/generated/SharedGoalDto";
export type { SharedKindDto } from "@contracts/generated/SharedKindDto";
export type { SharedProjectDto } from "@contracts/generated/SharedProjectDto";
export type { SortDirectionDto } from "@contracts/generated/SortDirectionDto";
export type { StatusUpdateDto } from "@contracts/generated/StatusUpdateDto";
export type { TableGroupingDto } from "@contracts/generated/TableGroupingDto";
export type { TaskCommentDto } from "@contracts/generated/TaskCommentDto";
export type { TaskDto } from "@contracts/generated/TaskDto";
export type { TaskSortDto } from "@contracts/generated/TaskSortDto";
export type { TaskSortFieldDto } from "@contracts/generated/TaskSortFieldDto";
export type { TaskStatusDto } from "@contracts/generated/TaskStatusDto";
export type { TaskValuesDto } from "@contracts/generated/TaskValuesDto";
export type { UnavailableShareDto } from "@contracts/generated/UnavailableShareDto";
export type { UpdateIterationRequest } from "@contracts/generated/UpdateIterationRequest";
export type { ViewAggregatesDto } from "@contracts/generated/ViewAggregatesDto";
export type { ViewDto } from "@contracts/generated/ViewDto";
export type { ViewLayoutDto } from "@contracts/generated/ViewLayoutDto";
export type { ViewValuesDto } from "@contracts/generated/ViewValuesDto";
export type { WeightedProgressDto } from "@contracts/generated/WeightedProgressDto";

export type { WipLaneDto } from "@contracts/generated/WipLaneDto";
export type { WipStatusDto } from "@contracts/generated/WipStatusDto";

export const REQUEST_ID_HEADER = "X-Request-Id";

export const exportRequestSchema = z.strictObject({
  includeAttachments: z.boolean().optional(),
}) satisfies z.ZodType<ExportRequest>;

export const backupPasswordRequestSchema = z.strictObject({
  password: z
    .string()
    .min(1)
    .max(2048)
    .refine((value) => Array.from(value).length <= 1024),
}) satisfies z.ZodType<BackupPasswordRequest>;

export const backupPreviewSchema = z
  .strictObject({
    version: z.literal(1),
    createdAt: z.iso.datetime({ offset: true }),
    projects: z.uint32(),
    goals: z.uint32(),
    tasks: z.uint32(),
    subtasks: z.uint32(),
    attachments: z.uint32(),
    omissions: z.array(z.string().min(1).max(128)).min(1).max(14).optional(),
    replacementToken: z
      .string()
      .regex(/^[a-f0-9]{64}$/)
      .optional(),
    transferToken: z
      .string()
      .regex(/^[a-f0-9]{64}$/)
      .optional(),
  })
  .refine(
    (value) => !value.omissions || !value.replacementToken
  ) satisfies z.ZodType<BackupPreviewDto>;

const assistantText = (limit: number) =>
  z
    .string()
    .refine(
      (text) =>
        text.trim().length > 0 &&
        new TextEncoder().encode(text).length <= limit &&
        !/\p{Cc}/u.test(text.replace(/[\t\r\n]/g, ""))
    );

export const saveAssistantReplySchema = z.strictObject({
  id: z.uuidv4(),
  prompt: assistantText(4096),
  reply: assistantText(16000),
}) satisfies z.ZodType<SaveAssistantReply>;

export const assistantReplySchema = saveAssistantReplySchema.extend({
  createdAt: z.iso.datetime({ offset: true }),
}) satisfies z.ZodType<AssistantReplyDto>;

export const providerSchema = z.strictObject({
  provider: z.enum(["openai", "anthropic", "openai-compatible"]),
  model: z.string().min(1).max(128),
  destination: z.url().max(512),
}) satisfies z.ZodType<ProviderDto>;

export const projectAssistantPreferenceSchema = z.strictObject({
  excluded: z.boolean(),
}) satisfies z.ZodType<ProjectAssistantPreference>;

export const providerChatRequestSchema = z.strictObject({
  model: z.string().regex(/^[a-zA-Z0-9._:/-]{1,128}$/),
  destination: z.string().min(1).max(512),
  sendPrompt: z.literal(true),
  prompt: z
    .string()
    .refine(
      (prompt) =>
        prompt.trim().length > 0 &&
        new TextEncoder().encode(prompt).length <= 4096 &&
        !/\p{Cc}/u.test(prompt.replace(/[\t\r\n]/g, ""))
    ),
}) satisfies z.ZodType<ProviderChatRequest>;

export const providerGoalChatRequestSchema = z.strictObject({
  turn: providerChatRequestSchema,
  sendGoalData: z.literal(true),
}) satisfies z.ZodType<ProviderGoalChatRequest>;

export const providerProjectChatRequestSchema = z.strictObject({
  turn: providerChatRequestSchema,
  sendProjectData: z.literal(true),
}) satisfies z.ZodType<ProviderProjectChatRequest>;

export const providerTaskChatRequestSchema = z.strictObject({
  turn: providerChatRequestSchema,
  sendTaskData: z.literal(true),
}) satisfies z.ZodType<ProviderTaskChatRequest>;

export const providerViewChatRequestSchema = z.strictObject({
  turn: providerChatRequestSchema,
  sendViewData: z.literal(true),
}) satisfies z.ZodType<ProviderViewChatRequest>;

export const rootResponseSchema = z.object({
  status: z.string(),
}) satisfies z.ZodType<RootResponse>;

export const healthResponseSchema = z.object({
  status: z.string(),
}) satisfies z.ZodType<HealthResponse>;

export const readyResponseSchema = z.object({
  status: z.string(),
  database: z.string(),
}) satisfies z.ZodType<ReadyResponse>;

export const errorResponseSchema = z.object({
  error: z.string(),
  code: z.string().optional(),
  field: z.string().optional(),
  details: z.record(z.string(), z.json()).optional(),
  requestId: z.string().optional(),
}) satisfies z.ZodType<ErrorResponse>;

/** `{ items, total }` list envelope around `item`. */
export function listResponseSchema<T extends z.ZodType>(item: T) {
  return z.object({
    items: z.array(item),
    total: z.number().int().nonnegative(),
  });
}

/** `{ data }` details envelope around `data`. Pass `schema.nullable()` when absence is valid. */
export function detailsResponseSchema<T extends z.ZodType>(data: T) {
  return z.object({ data });
}

const text = z.string().refine((value) => !value.includes("\0"));
const channel = z.int().min(0).max(255);
const rgb = z.tuple([channel, channel, channel]);
const presentation = z.strictObject({
  title: text.refine((value) => {
    // Count Unicode code points after Rust's White_Space trim.
    const points = Array.from(value);
    const content = (point: string) => /\P{White_Space}/u.test(point);
    const first = points.findIndex(content);
    return first >= 0 && points.length - first - points.reverse().findIndex(content) <= 160;
  }),
  description: text,
  icon: text,
  color: rgb.nullable(),
});

const record = {
  id: z.uuidv7(),
  revision: z
    .string()
    .regex(/^[1-9][0-9]{0,18}$/)
    .refine((value) => value.length < 19 || value <= "9223372036854775807"),
  createdAt: z.iso.datetime(),
  updatedAt: z.iso.datetime(),
};

export const encryptionSchema = z.strictObject({
  available: z.boolean(),
  encrypted: z.boolean(),
}) satisfies z.ZodType<EncryptionDto>;

const recordPositionSchema = z.strictObject({
  id: z.uuid(),
  after: z.number().int().nonnegative(),
}) satisfies z.ZodType<RecordPositionDto>;

export const readRecordsSchema = z.strictObject({
  spaces: z
    .array(recordPositionSchema)
    .min(1)
    .max(1000)
    .refine((spaces) => new Set(spaces.map(({ id }) => id)).size === spaces.length),
}) satisfies z.ZodType<ReadRecordsRequest>;

const envelopeSchema = z.strictObject({
  kid: z.string(),
  sealed: z.string(),
}) satisfies z.ZodType<EnvelopeDto>;

const sealedRecordSchema = z.strictObject({
  cachedHistory: z.uuid().optional(),
  kind: z.string(),
  id: z.uuid(),
  version: z.number().int().positive(),
  seq: z.number().int().positive(),
  content: envelopeSchema,
  removed: z.boolean(),
  fileId: z.uuid().nullable(),
}) satisfies z.ZodType<SealedRecordDto>;

export const spaceRecordsSchema = z.strictObject({
  spaceId: z.uuid(),
  records: z.array(sealedRecordSchema),
}) satisfies z.ZodType<SpaceRecordsDto>;

export const mcpSettingsSchema = z.strictObject({
  enabled: z.boolean(),
  allowDestructive: z.boolean(),
  // Null selects every project.
  projectIds: z
    .array(record.id)
    .min(1)
    .max(100)
    .refine((ids) => new Set(ids).size === ids.length)
    .nullable(),
}) satisfies z.ZodType<McpSettingsDto>;

export const mcpActionSchema = z.strictObject({
  id: record.id,
  tokenId: z.uuid(),
  recordId: z.uuid().nullable(),
  tool: z.string(),
  outcome: z.enum(["started", "succeeded", "failed"]),
  occurredAt: record.createdAt,
  canUndo: z.boolean(),
  undoneAt: record.createdAt.nullable(),
}) satisfies z.ZodType<McpActionDto>;

export const mcpUndoSchema = z.strictObject({
  skipped: z.int().nonnegative(),
}) satisfies z.ZodType<McpUndoDto>;

export const activitySchema = z.strictObject({
  revision: record.revision,
  actorUserId: z.uuid(),
  source: z.literal("taskies").optional(),
  occurredAt: record.createdAt,
  action: z.enum(["created", "updated", "deleted"]),
  changedFields: z.array(z.string()),
}) satisfies z.ZodType<ActivityDto>;

const searchHit = presentation.pick({ title: true }).extend({
  id: record.id,
  revision: record.revision,
});
export const searchHitSchema = z.discriminatedUnion("kind", [
  searchHit.extend({ kind: z.literal("goal") }),
  searchHit.extend({ kind: z.literal("project") }),
  searchHit.extend({ kind: z.literal("task"), projectId: record.id }),
]) satisfies z.ZodType<SearchHitDto>;

function hasChanges(patch: object) {
  return Object.values(patch).some((value) => value !== undefined);
}

const goalFields = presentation.extend({ order: z.uint32() });

export const goalSchema = goalFields.extend(record) satisfies z.ZodType<GoalDto>;

export const createGoalRequestSchema = goalFields.partial({
  description: true,
  icon: true,
  color: true,
  order: true,
}) satisfies z.ZodType<CreateGoalRequest>;

export const patchGoalRequestSchema = goalFields
  .partial()
  .refine(hasChanges) satisfies z.ZodType<PatchGoalRequest>;

const labelFields = z.strictObject({
  name: z.string().refine((name) => /\P{White_Space}/u.test(name) && !/\p{Cc}/u.test(name)),
  color: rgb,
  description: text,
});

export const labelSchema = labelFields.extend({
  ...record,
  projectId: z.uuidv7().nullable(),
}) satisfies z.ZodType<LabelDto>;

export const createLabelRequestSchema = labelFields
  .partial({ description: true })
  .extend({ projectId: z.guid().nullish() }) satisfies z.ZodType<CreateLabelRequest>;

export const patchLabelRequestSchema = labelFields
  .partial()
  .refine(hasChanges) satisfies z.ZodType<PatchLabelRequest>;

export const assignLabelRequestSchema = z.strictObject({
  labelId: z.guid(),
}) satisfies z.ZodType<AssignLabelRequest>;

export const labelAssignmentSchema = z.strictObject({
  ...record,
  labelId: z.uuidv7(),
  projectId: z.uuidv7(),
  taskId: z.uuidv7(),
  subtaskId: z.uuidv7().nullable(),
}) satisfies z.ZodType<LabelAssignmentDto>;

function linkServer(server: string) {
  if (server.length > 2048 || server.endsWith("/")) return false;
  try {
    const url = new URL(server);
    if (url.username || url.password) return false;
    const local = ["localhost", "127.0.0.1", "[::1]"].includes(url.hostname);
    return (
      (url.protocol === "https:" || (url.protocol === "http:" && local)) &&
      !server.includes("?") &&
      !server.includes("#") &&
      url.href.replace(/\/$/, "") === server
    );
  } catch {
    return false;
  }
}

export const appLinkSchema = z.strictObject({
  app: z.enum(["taskies", "habits", "milestones"]),
  server: z.string().refine(linkServer),
  id: z
    .string()
    .refine(
      (id) => /\P{White_Space}/u.test(id) && !/[\p{Cc}\p{Cs}]/u.test(id) && [...id].length <= 200
    ),
}) satisfies z.ZodType<AppLinkDto>;

const displayFileName = z
  .string()
  .refine(
    (name) =>
      /\P{White_Space}/u.test(name) &&
      !/^\p{White_Space}*\.{1,2}\p{White_Space}*$/u.test(name) &&
      !/[/:\\\p{Cc}]/u.test(name)
  );

export const patchAttachmentRequestSchema = z.strictObject({
  fileName: displayFileName.refine(
    (name) => !/\p{Bidi_Control}/u.test(name) && new TextEncoder().encode(name).length <= 255
  ),
}) satisfies z.ZodType<PatchAttachmentRequest>;

const attachment = {
  ...record,
  fileName: displayFileName,
  mediaType: z.string().min(1),
  byteSize: z.int().nonnegative(),
};

export const attachmentSchema = z.union([
  z.strictObject({
    ...attachment,
    goalId: z.uuidv7(),
    projectId: z.null(),
    taskId: z.null(),
    subtaskId: z.null(),
  }),
  z.strictObject({
    ...attachment,
    goalId: z.null(),
    projectId: z.uuidv7(),
    taskId: z.uuidv7(),
    subtaskId: z.uuidv7().nullable(),
  }),
]) satisfies z.ZodType<AttachmentDto>;

const dependencyPath = z.discriminatedUnion("kind", [
  z.strictObject({ kind: z.literal("project"), projectId: z.guid() }),
  z.strictObject({ kind: z.literal("task"), projectId: z.guid(), taskId: z.guid() }),
  z.strictObject({
    kind: z.literal("subtask"),
    projectId: z.guid(),
    taskId: z.guid(),
    subtaskId: z.guid(),
  }),
]) satisfies z.ZodType<DependencyPath>;

export const dependencyRequestSchema = z.strictObject({
  blocker: dependencyPath,
  blocked: dependencyPath,
}) satisfies z.ZodType<DependencyRequest>;

const dependencyEndpoint = z.strictObject({
  kind: z.enum(["project", "task", "subtask"]),
  id: z.uuidv7(),
}) satisfies z.ZodType<DependencyEndpoint>;

export const dependencySchema = z.strictObject({
  ...record,
  blocker: dependencyEndpoint,
  blocked: dependencyEndpoint,
}) satisfies z.ZodType<DependencyDto>;

const civilDate = z.iso
  .date()
  .refine((value) => !value.startsWith("0000-"))
  .nullable();

function orderedDates({ start, end }: { start?: string | null; end?: string | null }) {
  return !start || !end || start <= end;
}

const boardSwimlane = z.enum(["none", "priority", "assignee"]);
const tableGrouping = z.enum(["none", "status", "priority", "assignee"]);
export const TABLE_COLUMN_MIN_WIDTH = 88;
export const TABLE_COLUMN_MAX_WIDTH = 960;
const tableColumnKey = z.union([
  z.enum(["title", "priority", "status", "due"]),
  z.uuidv7().refine((id) => id === id.toLowerCase()),
]);
const tableColumns = z
  .array(tableColumnKey)
  .max(104)
  .refine(
    (columns) =>
      !columns.length || (columns.includes("title") && new Set(columns).size === columns.length)
  );
const tableColumnWidths = z
  .record(tableColumnKey, z.int().min(TABLE_COLUMN_MIN_WIDTH).max(TABLE_COLUMN_MAX_WIDTH))
  .refine((widths) => Object.keys(widths).length <= 104);
const layout = z.enum(["table", "board", "roadmap"]);
const taskSort = z
  .array(
    z.strictObject({
      field: z.enum(["title", "status", "priority", "start", "due"]),
      direction: z.enum(["asc", "desc"]),
    })
  )
  .max(2)
  .refine((levels) => new Set(levels.map(({ field }) => field)).size === levels.length);
const viewFields = presentation.pick({ title: true }).extend({
  layout,
  filter: z.string().refine((value) => Array.from(value).length <= 2048),
  sort: taskSort,
  order: z.uint32(),
});

const visibleFieldIds = z
  .array(z.uuidv7())
  .max(100)
  .refine((ids) => new Set(ids.map((id) => id.toLowerCase())).size === ids.length);

export const viewSchema = viewFields
  .extend({
    visibleFieldIds: visibleFieldIds.refine((ids) =>
      ids.every((id, index) => !index || ids[index - 1] < id)
    ),
    ...record,
    projectId: z.uuidv7(),
    boardColumnFieldId: z.uuidv7().nullable(),
    boardSwimlane,
    tableGrouping,
    tableColumnWidths,
    tableColumns,
    roadmapStartFieldId: z.uuidv7().nullable(),
    roadmapEndFieldId: z.uuidv7().nullable(),
  })
  .refine(
    (view) => view.layout === "table" || !view.tableColumns.length
  ) satisfies z.ZodType<ViewDto>;

export const createViewRequestSchema = viewFields.partial({
  filter: true,
  sort: true,
  order: true,
}) satisfies z.ZodType<CreateViewRequest>;

export const patchViewRequestSchema = viewFields
  .extend({
    visibleFieldIds,
    boardColumnFieldId: z.uuidv7().nullable(),
    boardSwimlane,
    tableGrouping,
    tableColumnWidths,
    tableColumns,
    roadmapStartFieldId: z.uuidv7().nullable(),
    roadmapEndFieldId: z.uuidv7().nullable(),
  })
  .partial()
  .refine(hasChanges)
  .refine((patch) => patch.layout !== "roadmap" || !patch.visibleFieldIds?.length)
  .refine(
    (patch) =>
      !patch.layout ||
      patch.layout === "table" ||
      (!Object.keys(patch.tableColumnWidths ?? {}).length && !patch.tableColumns?.length)
  ) satisfies z.ZodType<PatchViewRequest>;

const projectFields = presentation.extend({
  goalId: z.guid().nullable(),
  readme: text,
  start: civilDate,
  end: civilDate,
});
const projectState = {
  archived: z.boolean(),
  status: z.enum(["open", "inProgress", "completed"]),
};

export const projectSchema = projectFields
  .extend({ ...record, ...projectState, goalId: z.uuidv7().nullable() })
  .refine(orderedDates) satisfies z.ZodType<ProjectDto>;

const printable = (limit: number) =>
  text.refine(
    (value) =>
      value.trim().length > 0 && !/\p{Cc}/u.test(value) && Array.from(value).length <= limit
  );
const unit = printable(16);
const fieldDefinition = presentation.pick({ title: true }).extend({
  type: z.enum(["text", "number", "date", "singleSelect", "iteration"]),
  unit: unit.nullable(),
  order: z.uint32(),
});

function validUnit(field: { type: string; unit?: string | null }) {
  return field.unit == null || field.type === "number";
}

export const fieldSchema = fieldDefinition
  .extend({ ...record, projectId: record.id })
  .refine(validUnit) satisfies z.ZodType<FieldDto>;

const taskValuesSchema = z.strictObject({
  taskId: record.id,
  taskRevision: record.revision,
  values: z.array(text.refine((value) => Array.from(value).length <= 161).nullable()).max(100),
}) satisfies z.ZodType<TaskValuesDto>;

export const viewValuesSchema = z
  .strictObject({
    boardFieldRevision: record.revision.nullable(),
    fields: z.array(fieldSchema).min(1).max(100),
    items: z.array(taskValuesSchema).max(50),
  })
  .refine(
    ({ fields, items }) =>
      fields.length * items.length <= 400 &&
      new Set(fields.map(({ id }) => id)).size === fields.length &&
      new Set(items.map(({ taskId }) => taskId)).size === items.length &&
      items.every(({ values }) => values.length === fields.length)
  ) satisfies z.ZodType<ViewValuesDto>;

export const createFieldRequestSchema = fieldDefinition
  .extend({
    unit: unit.optional(),
    order: z.uint32().optional(),
  })
  .refine(validUnit) satisfies z.ZodType<CreateFieldRequest>;

export const patchFieldRequestSchema = fieldDefinition
  .omit({ type: true })
  .partial()
  .refine(hasChanges) satisfies z.ZodType<PatchFieldRequest>;

export const fieldValueSchema = z.discriminatedUnion("type", [
  z.strictObject({
    type: z.literal("text"),
    value: text.refine((value) => Array.from(value).length <= 4096),
  }),
  z.strictObject({ type: z.literal("number"), value: z.number() }),
  z.strictObject({ type: z.literal("date"), value: civilDate.unwrap() }),
  z.strictObject({ type: z.literal("singleSelect"), value: record.id }),
  z.strictObject({ type: z.literal("iteration"), value: record.id }),
]) satisfies z.ZodType<FieldValueDto>;

export const createProjectRequestSchema = projectFields
  .extend({ initialLayout: layout.optional() })
  .partial({
    goalId: true,
    description: true,
    icon: true,
    color: true,
    readme: true,
    start: true,
    end: true,
  })
  .refine(orderedDates) satisfies z.ZodType<CreateProjectRequest>;

export const copyProjectRequestSchema = projectFields
  .pick({ title: true })
  .extend({
    ...projectFields.pick({ goalId: true, start: true, end: true }).partial().shape,
    includeTasks: z.boolean(),
  })
  .refine(orderedDates) satisfies z.ZodType<CopyProjectRequest>;

export const patchProjectRequestSchema = projectFields
  .extend(projectState)
  .partial()
  .extend({ confirmSharing: z.boolean().optional() })
  .refine(({ confirmSharing, ...patch }) => hasChanges(patch))
  .refine(orderedDates) satisfies z.ZodType<PatchProjectRequest>;

const taskFields = presentation.pick({ title: true, description: true }).extend({
  priority: z.enum(["low", "medium", "high", "urgent"]),
  order: z.uint32(),
  estimate: z.number().min(0).max(100_000).nullable(),
  trackedMinutes: z.uint32().nullable(),
  start: civilDate,
  end: civilDate,
});
const taskStatus = z.enum(["todo", "inProgress", "done"]);
const movePosition = {
  taskRevision: record.revision,
  previousId: record.id.nullable(),
  nextId: record.id.nullable(),
};

export const moveTaskRequestSchema = z
  .strictObject({ ...movePosition, status: taskStatus.optional() })
  .refine(
    ({ previousId, nextId }) => !previousId || previousId !== nextId
  ) satisfies z.ZodType<MoveTaskRequest>;

export const moveBoardTaskRequestSchema = z
  .strictObject({
    ...movePosition,
    fieldId: record.id,
    fieldRevision: record.revision,
    value: z
      .strictObject({ type: z.enum(["singleSelect", "iteration"]), value: record.id })
      .nullable(),
  })
  .refine(
    ({ previousId, nextId }) => !previousId || previousId !== nextId
  ) satisfies z.ZodType<MoveBoardTaskRequest>;

const wipLane = z.discriminatedUnion("kind", [
  z.strictObject({ kind: z.literal("status"), status: taskStatus }),
  z.strictObject({ kind: z.literal("singleSelect"), id: record.id }),
  z.strictObject({ kind: z.literal("iteration"), id: record.id }),
  z.strictObject({ kind: z.literal("unassigned") }),
]);
export const wipLimitSize = z.number().int().min(0).max(100_000);
const wipLimit = z.strictObject({ lane: wipLane, maxItems: wipLimitSize });

export const wipStatusSchema = wipLimit
  .extend({
    count: z.number().int().nonnegative(),
    warning: z.boolean(),
  })
  .refine(
    ({ count, maxItems, warning }) => warning === count > maxItems
  ) satisfies z.ZodType<WipStatusDto>;

export const replaceWipLimitsSchema = z.strictObject({
  limits: z.array(wipLimit).max(100),
}) satisfies z.ZodType<ReplaceWipLimitsRequest>;

const assignees = z.array(z.uuid());

export const taskSchema = taskFields
  .extend({
    ...record,
    assignees,
    projectId: z.uuidv7(),
    parentTaskId: z.uuidv7().nullable(),
    status: taskStatus,
  })
  .refine(orderedDates) satisfies z.ZodType<TaskDto>;

const role = z.enum(["viewer", "editor", "owner"]);

export const memberSchema = z.strictObject({
  id: z.uuid(),
  name: z.string(),
  username: z.string().nullable(),
  savedName: z.string().optional(),
  role,
  joined: z.boolean(),
  inherited: z.boolean(),
  you: z.boolean(),
}) satisfies z.ZodType<MemberDto>;

export const inviteMemberSchema = z.strictObject({
  account: z.string().trim().min(1).max(254),
  role: role.exclude(["owner"]),
}) satisfies z.ZodType<InviteMemberRequest>;

export const memberRoleSchema = inviteMemberSchema.pick({
  role: true,
}) satisfies z.ZodType<MemberRoleRequest>;

export const invitationSchema = z.strictObject({
  id: record.id,
  kind: z.enum(["goal", "project"]),
  title: z.string(),
  owner: z.string(),
  ownerUsername: z.string().optional(),
  savedName: z.string().optional(),
  role,
}) satisfies z.ZodType<InvitationDto>;

const sharedGoalSchema = z.strictObject({
  goal: goalSchema,
  owner: z.string(),
  role,
}) satisfies z.ZodType<SharedGoalDto>;

const sharedProjectSchema = z.strictObject({
  project: projectSchema,
  owner: z.string(),
  role,
}) satisfies z.ZodType<SharedProjectDto>;

const unavailableShareSchema = z.strictObject({
  id: record.id,
  kind: z.enum(["goal", "project"]),
  owner: z.string(),
  role: z.enum(["viewer", "editor"]),
}) satisfies z.ZodType<UnavailableShareDto>;

export const sharedSchema = z.strictObject({
  goals: z.array(sharedGoalSchema),
  projects: z.array(sharedProjectSchema),
  unavailable: z.array(unavailableShareSchema),
}) satisfies z.ZodType<SharedDto>;

export const assigneeLimit = 10;
export const setAssigneesSchema = z.strictObject({
  accountIds: assignees.max(assigneeLimit),
}) satisfies z.ZodType<SetAssigneesRequest>;

export const relocateTaskRequestSchema = z.strictObject({
  projectId: z.uuid(),
  confirmSharing: z.boolean().optional(),
}) satisfies z.ZodType<RelocateTaskRequest>;

const commentBody = z.string().refine((value) => {
  const length = Array.from(value.trim()).length;
  return length > 0 && length <= 2000;
});

export const createTaskCommentSchema = z.strictObject({
  body: commentBody,
}) satisfies z.ZodType<CreateTaskCommentRequest>;

export const taskCommentSchema = z.strictObject({
  id: record.id,
  authorId: z.uuid(),
  authorName: z.string().nullable(),
  body: commentBody,
  createdAt: z.iso.datetime(),
}) satisfies z.ZodType<TaskCommentDto>;

export const notificationSchema = z.strictObject({
  id: record.id,
  kind: z.enum(["assigned", "mentioned", "commented"]),
  actor: z.string().nullable(),
  actorUsername: z.string().optional(),
  savedName: z.string().optional(),
  projectId: record.id,
  projectTitle: z.string(),
  taskId: record.id,
  taskTitle: z.string(),
  read: z.boolean(),
  createdAt: z.iso.datetime(),
}) satisfies z.ZodType<NotificationDto>;

export const markNotificationSchema = z.strictObject({
  read: z.boolean(),
}) satisfies z.ZodType<MarkNotificationRequest>;

export const notificationSettingsSchema = z.strictObject({
  assigned: z.boolean(),
  mentioned: z.boolean(),
  commented: z.boolean(),
  mutedProjects: z.array(record.id),
}) satisfies z.ZodType<NotificationSettingsDto>;

const statusUpdateFields = {
  state: z.enum(["onTrack", "atRisk", "offTrack", "complete"]),
  note: z.string().refine((value) => Array.from(value.trim()).length <= 2000),
  start: civilDate,
  target: civilDate,
};

export const saveStatusUpdateSchema = z
  .strictObject(statusUpdateFields)
  .refine(({ start, target }) =>
    orderedDates({ start, end: target })
  ) satisfies z.ZodType<SaveStatusUpdateRequest>;

export const statusUpdateSchema = z.strictObject({
  id: record.id,
  kind: z.enum(["goal", "project"]),
  itemId: record.id,
  authorId: z.uuid(),
  authorName: z.string().nullable(),
  ...statusUpdateFields,
  createdAt: z.iso.datetime(),
  editedAt: z.iso.datetime().nullable(),
}) satisfies z.ZodType<StatusUpdateDto>;

const fieldOptionSchema = z.strictObject({
  id: record.id,
  name: printable(64),
  color: rgb,
  description: text.refine((value) => Array.from(value).length <= 256),
}) satisfies z.ZodType<FieldOptionDto>;

const optionInput = fieldOptionSchema.partial({ id: true }) satisfies z.ZodType<FieldOptionInput>;

function uniqueOptions(options: FieldOptionInput[]) {
  const ids = options.flatMap(({ id }) => (id ? [id.toLowerCase()] : []));
  return (
    new Set(ids).size === ids.length &&
    new Set(options.map(({ name }) => name.trim().toLowerCase())).size === options.length
  );
}

export const fieldOptionsSchema = z.strictObject({
  options: z.array(fieldOptionSchema).max(32).refine(uniqueOptions),
}) satisfies z.ZodType<FieldOptionsDto>;

export const replaceFieldOptionsSchema = z.strictObject({
  options: z.array(optionInput).max(32).refine(uniqueOptions),
}) satisfies z.ZodType<ReplaceFieldOptionsRequest>;

const cadence = z.strictObject({
  durationDays: z.int().min(1).max(366),
  breakDays: z.int().min(0).max(365),
}) satisfies z.ZodType<IterationCadenceDto>;

export const iterationScheduleSchema = z.strictObject({
  schedule: cadence.nullable(),
}) satisfies z.ZodType<IterationScheduleDto>;

export const appendIterationsSchema = cadence.partial({ breakDays: true }).extend({
  firstDate: civilDate.unwrap(),
  count: z.int().min(1).max(52),
}) satisfies z.ZodType<AppendIterationsRequest>;

export const updateIterationSchema = z.strictObject({
  name: fieldOptionSchema.shape.name.nullable(),
  durationDays: cadence.shape.durationDays,
}) satisfies z.ZodType<UpdateIterationRequest>;

export const iterationSchema = z
  .strictObject({
    id: record.id,
    ordinal: z.number().int().positive(),
    firstDate: civilDate.unwrap(),
    lastDate: civilDate.unwrap(),
    durationDays: cadence.shape.durationDays,
    name: updateIterationSchema.shape.name,
  })
  .refine(
    ({ firstDate, lastDate, durationDays }) =>
      Date.parse(lastDate) - Date.parse(firstDate) === (durationDays - 1) * 86_400_000
  ) satisfies z.ZodType<IterationDto>;

export const iterationProgressSchema = z
  .strictObject({
    fieldId: record.id,
    fieldTitle: z.string().min(1).max(320),
    iteration: iterationSchema,
    planned: z.int().nonnegative(),
    done: z.int().nonnegative(),
  })
  .refine(({ planned, done }) => done <= planned) satisfies z.ZodType<IterationProgressDto>;

export const iterationBatchSchema = z.strictObject({
  iterations: z.array(iterationSchema).min(1).max(52),
}) satisfies z.ZodType<IterationBatchDto>;

const boardTaskSchema = z.strictObject({
  task: taskSchema,
  columnId: record.id.nullable(),
}) satisfies z.ZodType<BoardTaskDto>;

export const boardTasksSchema = z
  .strictObject({
    fieldId: record.id,
    fieldRevision: record.revision,
    source: z.discriminatedUnion("type", [
      z.strictObject({
        type: z.literal("singleSelect"),
        options: z.array(fieldOptionSchema).max(32),
      }),
      z.strictObject({ type: z.literal("iteration") }),
    ]),
    items: z.array(boardTaskSchema),
    total: z.number().int().nonnegative(),
  })
  .refine(({ source, items }) => {
    if (source.type === "iteration") return true;
    const { options } = source;
    const choices = new Set(options.map(({ id }) => id));
    return (
      choices.size === options.length &&
      items.every(({ columnId }) => columnId === null || choices.has(columnId))
    );
  }) satisfies z.ZodType<BoardTasksDto>;

export const roadmapTaskSchema = z.strictObject({
  task: taskSchema,
  start: civilDate,
  end: civilDate,
}) satisfies z.ZodType<RoadmapTaskDto>;

export const roadmapDatesSchema = z
  .strictObject({
    taskRevision: record.revision,
    start: civilDate,
    end: civilDate,
  })
  .refine(orderedDates) satisfies z.ZodType<RoadmapDatesDto>;

// Match the planning service's UTF-8 limit for new text. Reads can include older descriptions.
export const descriptionInputSchema = text.refine(
  (value) => new TextEncoder().encode(value).byteLength <= 64 * 1024,
  "Use at most 64 KiB of UTF-8 text."
);

const taskInput = taskFields.extend({
  description: descriptionInputSchema,
  status: taskStatus,
});

export const createTaskRequestSchema = taskInput
  .partial({
    description: true,
    priority: true,
    status: true,
    order: true,
    estimate: true,
    trackedMinutes: true,
    start: true,
    end: true,
  })
  .refine(orderedDates) satisfies z.ZodType<CreateTaskRequest>;

export const patchTaskRequestSchema = taskInput
  .partial()
  .refine(hasChanges)
  .refine(orderedDates) satisfies z.ZodType<PatchTaskRequest>;

export const taskBatchLimit = 50;
export const patchTasksRequestSchema = z
  .strictObject({
    items: z
      .array(z.strictObject({ id: record.id, revision: record.revision }))
      .min(1)
      .max(taskBatchLimit)
      .refine((items) => new Set(items.map(({ id }) => id.toLowerCase())).size === items.length),
    status: taskStatus.optional(),
    priority: taskFields.shape.priority.optional(),
  })
  .refine(
    ({ status, priority }) => status !== undefined || priority !== undefined
  ) satisfies z.ZodType<PatchTasksRequest>;

const count = z.int().nonnegative();
const conversionTasks = z
  .array(z.strictObject({ id: record.id, revision: record.revision }))
  .max(1024)
  .refine((items) => new Set(items.map(({ id }) => id.toLowerCase())).size === items.length);

export const fieldImpactSchema = z
  .strictObject({ taskCount: count, conversionTasks: conversionTasks.nullable() })
  .refine(
    ({ taskCount, conversionTasks }) =>
      conversionTasks === null || taskCount === conversionTasks.length
  ) satisfies z.ZodType<FieldImpactDto>;

export const deleteFieldRequestSchema = z.strictObject({
  taskCount: count,
}) satisfies z.ZodType<DeleteFieldRequest>;

export const convertFieldRequestSchema = z.strictObject({
  type: z.literal("singleSelect"),
  tasks: conversionTasks,
}) satisfies z.ZodType<ConvertFieldRequest>;

export const numberStatsSchema = z
  .strictObject({
    taskCount: count,
    valueCount: count,
    sum: z.number(),
    average: z.number().nullable(),
    min: z.number().nullable(),
    max: z.number().nullable(),
  })
  .refine(
    ({ taskCount, valueCount, sum, average, min, max }) =>
      valueCount <= taskCount &&
      (valueCount === 0
        ? sum === 0 && average === null && min === null && max === null
        : average !== null && min !== null && max !== null && min <= max)
  ) satisfies z.ZodType<NumberStatsDto>;

export const aggregateGroupSchema = z.discriminatedUnion("kind", [
  z.strictObject({ kind: z.literal("status"), status: taskStatus, stats: numberStatsSchema }),
  z.strictObject({
    kind: z.literal("priority"),
    priority: taskFields.shape.priority,
    stats: numberStatsSchema,
  }),
]) satisfies z.ZodType<AggregateGroupDto>;

export const viewAggregatesSchema = z.strictObject({
  overall: numberStatsSchema,
  groups: z.array(aggregateGroupSchema).max(4),
}) satisfies z.ZodType<ViewAggregatesDto>;

export const projectCountsSchema = z.strictObject({
  open: count,
  inProgress: count,
  completed: count,
}) satisfies z.ZodType<ProjectCountsDto>;

export const progressSchema = z
  .strictObject({
    done: count,
    total: count,
  })
  .refine(({ done, total }) => done <= total) satisfies z.ZodType<ProgressDto>;

export const projectProgressSchema = z.strictObject({
  id: z.uuidv7(),
  progress: progressSchema,
  overdue: count,
}) satisfies z.ZodType<ProjectProgressDto>;

export const projectProgressSampleSchema = z.strictObject({
  day: z.iso.date(),
  progress: progressSchema,
}) satisfies z.ZodType<ProjectProgressSampleDto>;

export const weightedProgressSchema = z
  .strictObject({
    donePoints: z.number().nonnegative(),
    totalPoints: z.number().positive(),
    fraction: z.number().min(0).max(1),
  })
  .refine(
    ({ donePoints, totalPoints }) => donePoints <= totalPoints
  ) satisfies z.ZodType<WeightedProgressDto>;
