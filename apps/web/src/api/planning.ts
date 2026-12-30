import {
  type BoardTasksDto,
  boardTasksSchema,
  type CreateGoalRequest,
  type CreateProjectRequest,
  type CreateTaskRequest,
  type CreateViewRequest,
  createGoalRequestSchema,
  createProjectRequestSchema,
  createTaskRequestSchema,
  createViewRequestSchema,
  type DependencyDto,
  dependencyRequestSchema,
  dependencySchema,
  detailsResponseSchema,
  fieldSchema,
  type GoalDto,
  goalSchema,
  iterationProgressSchema,
  iterationSchema,
  listResponseSchema,
  type MoveBoardTaskRequest,
  type MoveTaskRequest,
  moveBoardTaskRequestSchema,
  moveTaskRequestSchema,
  type PatchGoalRequest,
  type PatchProjectRequest,
  type PatchTaskRequest,
  type PatchViewRequest,
  type ProjectDto,
  patchGoalRequestSchema,
  patchProjectRequestSchema,
  patchTaskRequestSchema,
  patchTasksRequestSchema,
  patchViewRequestSchema,
  projectProgressSampleSchema,
  projectProgressSchema,
  projectSchema,
  type ReplaceWipLimitsRequest,
  type RoadmapDatesDto,
  replaceWipLimitsSchema,
  roadmapDatesSchema,
  roadmapTaskSchema,
  searchHitSchema,
  type TaskDto,
  taskSchema,
  type ViewDto,
  viewAggregatesSchema,
  viewSchema,
  viewValuesSchema,
  wipStatusSchema,
} from "@milestones/contracts";
import { answeredLocally, type BrowserOptions, browserFetch } from "@web/api/browser";
import { readError } from "@web/api/errors";
import { type ZodType, z } from "zod";

type Page = {
  limit: number;
  offset: number;
};

export type TaskSelection = { goalIds: string[]; projectIds: string[] };
export const taskSelectionLimit = 50;

export class OwnerMismatch extends Error {}

export class PlanningDataError extends Error {
  constructor() {
    super("The server returned invalid planning data.");
    this.name = "PlanningDataError";
  }
}

export class PlanningProjectArchivedError extends Error {
  constructor() {
    super("The project is archived.");
    this.name = "PlanningProjectArchivedError";
  }
}

const goals = "/v1/goals";
const projects = "/v1/projects";
const pageEnvelope = listResponseSchema(z.unknown());
const projectDependencyList = listResponseSchema(dependencySchema);
const taskList = listResponseSchema(taskSchema);
const progressList = listResponseSchema(projectProgressSchema);
const roadmapList = listResponseSchema(roadmapTaskSchema);
const iterationList = listResponseSchema(iterationSchema);
const fieldList = listResponseSchema(fieldSchema);
const wipList = listResponseSchema(wipStatusSchema);
const boardDetails = detailsResponseSchema(boardTasksSchema);
const viewList = listResponseSchema(viewSchema);
const searchList = listResponseSchema(searchHitSchema);
const goalDetails = detailsResponseSchema(goalSchema);
const projectDetails = detailsResponseSchema(projectSchema);
const taskDetails = detailsResponseSchema(taskSchema);
const roadmapDates = detailsResponseSchema(roadmapDatesSchema);
const viewDetails = detailsResponseSchema(viewSchema);
const aggregateDetails = detailsResponseSchema(viewAggregatesSchema);
const historyDetails = detailsResponseSchema(projectProgressSampleSchema.array().max(366));
const valuesDetails = detailsResponseSchema(viewValuesSchema);

function pageQuery({ limit, offset }: Page) {
  return new URLSearchParams({ limit: String(limit), offset: String(offset) });
}

export async function searchPlanning(term: string, page: Page, owner: string, signal: AbortSignal) {
  const query = pageQuery(page);
  query.set("q", term);
  const response = await planningResponse(`/v1/search?${query}`, { owner, signal });
  const result = await decode(response, searchList);
  if (
    result.items.length !== Math.max(0, Math.min(page.limit, result.total - page.offset)) ||
    new Set(result.items.map(({ id }) => id)).size !== result.items.length
  )
    throw new PlanningDataError();
  return result;
}

export function projectPath(id: string) {
  return `${projects}/${projectSchema.shape.id.parse(id)}`;
}

export async function planningResponse(
  path: string,
  options: BrowserOptions,
  expected = options.method === "POST" ? 201 : options.method === "DELETE" ? 204 : 200
) {
  const response = await browserFetch(path, options);
  if (!response.ok) throw await readError(response);
  if (response.status !== expected) throw new PlanningDataError();
  return response;
}

export async function decode<T>(response: Response, schema: ZodType<T>): Promise<T> {
  const data: unknown = await response.json().catch((error: unknown) => {
    if (error instanceof SyntaxError) throw new PlanningDataError();
    throw error;
  });
  const result = schema.safeParse(data);
  if (!result.success) throw new PlanningDataError();
  return result.data;
}

/** A saved label can come only from the unlocked device. */
export async function decodePeople<T extends { savedName?: string }>(
  response: Response,
  schema: ZodType<{ items: T[]; total: number }>
) {
  const list = await decode(response, schema);
  if (!answeredLocally(response)) {
    for (const item of list.items) item.savedName = undefined;
  }
  return list;
}

type CheckOwner = (owner: string | null) => void;

/** A bad row does not invalidate its neighbours. Only use this for independent records. */
export function readItems<T>(rows: unknown[], schema: ZodType<T>, reject?: (row: unknown) => void) {
  const items: T[] = [];
  for (const row of rows) {
    const result = schema.safeParse(row);
    if (result.success) items.push(result.data);
    else reject?.(row);
  }
  return items;
}

export async function readPage<T>(
  response: Response,
  schema: ZodType<T>,
  reject?: (row: unknown) => void
) {
  const page = await decode(response, pageEnvelope);
  const items = readItems(page.items, schema, reject);
  return { items, total: page.total, omitted: page.items.length - items.length };
}

export async function listGoals(page: Page, signal?: AbortSignal, checkOwner?: CheckOwner) {
  const response = await planningResponse(`${goals}?${pageQuery(page)}`, { signal });
  checkOwner?.(response.headers.get("X-Milestones-Owner"));
  return readPage(response, goalSchema);
}

function selectedIds(ids: string[], schema: ZodType<string>) {
  if (!ids.length || ids.length > taskSelectionLimit) throw new PlanningDataError();
  const values = ids.map((id) => schema.parse(id).toLowerCase());
  if (new Set(values).size !== values.length) throw new PlanningDataError();
  return values.join(",");
}

export async function listProjects(
  page: Page & { archived?: boolean },
  signal?: AbortSignal,
  checkOwner?: CheckOwner
) {
  const query = pageQuery(page);
  if (page.archived !== undefined) query.set("archived", String(page.archived));
  const response = await planningResponse(`${projects}?${query}`, { signal });
  checkOwner?.(response.headers.get("X-Milestones-Owner"));
  return readPage(response, projectSchema);
}

export async function listTasks(projectId: string, page: Page, signal?: AbortSignal) {
  const response = await planningResponse(`${projectPath(projectId)}/tasks?${pageQuery(page)}`, {
    signal,
  });
  return decode(response, taskList);
}

export async function listOpenTasks(
  owner: string,
  page: Page & { assigned: boolean },
  signal: AbortSignal
) {
  const query = pageQuery(page);
  if (page.assigned) query.set("assignedToMe", "true");
  const response = await planningResponse(`/v1/planning/open-tasks?${query}`, { signal });
  const account = response.headers.get("X-Milestones-Owner");
  if (account === null) throw new PlanningDataError();
  if (account !== owner) throw new OwnerMismatch();
  const result = await decode(response, taskList);
  const { items, total } = result;
  if (
    items.length !== Math.max(0, Math.min(page.limit, total - page.offset)) ||
    new Set(items.map(({ id }) => id)).size !== items.length ||
    items.some(({ status, parentTaskId }) => status === "done" || parentTaskId !== null)
  )
    throw new PlanningDataError();
  return result;
}

export async function listProjectProgress(page: Page, owner: string, signal: AbortSignal) {
  const response = await planningResponse(`/v1/planning/progress?${pageQuery(page)}`, {
    owner,
    signal,
  });
  return decode(response, progressList);
}

export async function listPlanningTasks(
  selection: TaskSelection,
  page: Page,
  signal?: AbortSignal
) {
  const query = pageQuery(page);
  const { goalIds, projectIds } = selection;
  const count = goalIds.length + projectIds.length;
  if (!count || count > taskSelectionLimit) throw new PlanningDataError();
  if (goalIds.length) query.set("goalIds", selectedIds(goalIds, goalSchema.shape.id));
  if (projectIds.length) query.set("projectIds", selectedIds(projectIds, projectSchema.shape.id));
  return decode(await planningResponse(`/v1/planning/tasks?${query}`, { signal }), taskList);
}

export async function listViews(projectId: string, page: Page, signal?: AbortSignal) {
  const response = await planningResponse(`${projectPath(projectId)}/views?${pageQuery(page)}`, {
    signal,
  });
  return decode(response, viewList);
}

export async function listFields(projectId: string, page: Page, signal?: AbortSignal) {
  const response = await planningResponse(`${projectPath(projectId)}/fields?${pageQuery(page)}`, {
    signal,
  });
  const fields = await decode(response, fieldList);
  if (fields.total > 100) throw new PlanningDataError();
  return fields;
}

export async function listIterations(
  projectId: string,
  { fieldId, fieldRevision }: Pick<BoardTasksDto, "fieldId" | "fieldRevision">,
  page: Page,
  signal?: AbortSignal
) {
  const field = fieldSchema.shape.id.parse(fieldId);
  const response = await planningResponse(
    `${projectPath(projectId)}/fields/${field}/iterations?${pageQuery(page)}`,
    { signal }
  );
  if (response.headers.get("ETag") !== `"${fieldRevision}"`) throw new PlanningDataError();
  return decode(response, iterationList);
}

export async function listViewTasks(
  view: ViewVersion,
  page: Page & { filter?: string },
  signal?: AbortSignal
) {
  const query = pageQuery(page);
  if (page.filter !== undefined) query.set("filter", page.filter);
  const response = await planningResponse(`${viewPath(view)}/tasks?${query}`, { signal });
  requireViewRevision(view, response);
  return decode(response, taskList);
}

export async function listRoadmapTasks(
  view: ViewVersion,
  page: Page & { filter?: string },
  signal?: AbortSignal
) {
  const query = pageQuery(page);
  if (page.filter !== undefined) query.set("filter", page.filter);
  const response = await planningResponse(`${viewPath(view)}/roadmap-tasks?${query}`, { signal });
  requireViewRevision(view, response);
  return decode(response, roadmapList);
}

export async function listBoardTasks(
  view: ViewVersion & Pick<ViewDto, "boardColumnFieldId">,
  page: Page & { filter?: string },
  signal?: AbortSignal
) {
  const query = pageQuery(page);
  if (page.filter !== undefined) query.set("filter", page.filter);
  const response = await planningResponse(`${viewPath(view)}/board-tasks?${query}`, { signal });
  requireViewRevision(view, response);
  const { data } = await decode(response, boardDetails);
  if (view.boardColumnFieldId !== data.fieldId) throw new PlanningDataError();
  return data;
}

export function viewValuesLimit(fieldCount: number) {
  return Math.min(taskSelectionLimit, Math.floor(400 / fieldCount));
}

export type ViewBoardField = {
  fieldRevision: string;
  type: BoardTasksDto["source"]["type"];
};

export async function getViewValues(
  view: ViewDto,
  {
    owner,
    tasks,
    filter,
    board,
  }: {
    owner: string;
    tasks: TaskDto[];
    filter?: string;
    board?: ViewBoardField;
  },
  signal: AbortSignal
) {
  const fields = new Set(view.visibleFieldIds);
  const ids = new Map(tasks.map((task) => [task.id, task.revision]));
  if (
    view.layout === "roadmap" ||
    !fields.size ||
    Boolean(board) !== (view.layout === "board" && view.boardColumnFieldId !== null) ||
    tasks.length > viewValuesLimit(fields.size) ||
    tasks.some(
      ({ projectId, parentTaskId }) => projectId !== view.projectId || parentTaskId !== null
    )
  )
    throw new PlanningDataError();
  const query = new URLSearchParams({
    taskIds: selectedIds(
      tasks.map(({ id }) => id),
      taskSchema.shape.id
    ),
  });
  if (filter !== undefined) query.set("filter", filter);
  const response = await planningResponse(`${viewPath(view)}/field-values?${query}`, {
    signal,
    owner,
  });
  const account = response.headers.get("X-Milestones-Owner");
  if (account === null) throw new PlanningDataError();
  if (account !== owner) throw new OwnerMismatch();
  requireViewRevision(view, response);
  const { data } = await decode(response, valuesDetails);
  if (
    data.boardFieldRevision !== (board?.fieldRevision ?? null) ||
    data.fields.length !== fields.size ||
    data.fields.some((field, index) => {
      const previous = data.fields[index - 1];
      return (
        !fields.delete(field.id) ||
        field.projectId !== view.projectId ||
        (previous &&
          (field.order < previous.order ||
            (field.order === previous.order && field.id <= previous.id))) ||
        (board &&
          field.id === view.boardColumnFieldId &&
          (field.revision !== board.fieldRevision || field.type !== board.type))
      );
    }) ||
    data.items.length !== tasks.length ||
    data.items.some(
      ({ taskId, taskRevision, values }) =>
        values.length !== data.fields.length ||
        ids.get(taskId) !== taskRevision ||
        !ids.delete(taskId)
    )
  )
    throw new PlanningDataError();
  return data;
}

export async function listWipLimits(
  view: ViewVersion,
  filter: string | undefined,
  signal: AbortSignal
) {
  const query = filter === undefined ? "" : `?${new URLSearchParams({ filter })}`;
  const response = await planningResponse(`${viewPath(view)}/wip-limits${query}`, { signal });
  if (response.headers.get("ETag") !== viewETag(view)) throw new PlanningDataError();
  const { items, total } = await decode(response, wipList);
  if (items.length !== total || total > 100) throw new PlanningDataError();
  return items;
}

export async function replaceWipLimits(
  view: ViewVersion,
  input: ReplaceWipLimitsRequest,
  signal: AbortSignal
) {
  await planningResponse(
    `${viewPath(view)}/wip-limits`,
    {
      method: "PUT",
      ifMatch: viewETag(view),
      body: replaceWipLimitsSchema.parse(input),
      signal,
    },
    204
  );
}

export type MissingWipLimit = { optionId: string; fieldRevision: string };

export async function removeUnavailableWipLimit(
  view: ViewVersion,
  { optionId, fieldRevision }: MissingWipLimit,
  signal: AbortSignal
) {
  const option = fieldSchema.shape.id.parse(optionId);
  await planningResponse(`${viewPath(view)}/wip-limits/options/${option}`, {
    method: "DELETE",
    ifMatch: viewETag(view),
    fieldRevision: fieldSchema.shape.revision.parse(fieldRevision),
    signal,
  });
}

export async function listDependencies(page: Page, owner: string, signal: AbortSignal) {
  const response = await planningResponse(`/v1/dependencies?${pageQuery(page)}`, { owner, signal });
  return decode(response, projectDependencyList);
}

export async function addProjectDependency(
  blockerId: string,
  blockedId: string,
  owner: string,
  signal: AbortSignal
) {
  const response = await planningResponse("/v1/dependencies", {
    method: "POST",
    body: dependencyRequestSchema.parse({
      blocker: { kind: "project", projectId: blockerId },
      blocked: { kind: "project", projectId: blockedId },
    }),
    owner,
    signal,
  });
  const { data } = await decode(response, detailsResponseSchema(dependencySchema));
  if (
    data.blocker.kind !== "project" ||
    data.blocker.id !== blockerId ||
    data.blocked.kind !== "project" ||
    data.blocked.id !== blockedId ||
    response.headers.get("ETag") !== `"${data.revision}"`
  )
    throw new PlanningDataError();
  return data;
}

export async function listProjectTaskDependencies(
  projectId: string,
  page: Page,
  signal?: AbortSignal
) {
  const response = await planningResponse(
    `${projectPath(projectId)}/task-dependencies?${pageQuery(page)}`,
    { signal }
  );
  return decode(response, projectDependencyList);
}

export async function addTaskDependency(
  projectId: string,
  blockerId: string,
  blockedId: string,
  signal: AbortSignal
) {
  const response = await planningResponse("/v1/dependencies", {
    method: "POST",
    body: dependencyRequestSchema.parse({
      blocker: { kind: "task", projectId, taskId: blockerId },
      blocked: { kind: "task", projectId, taskId: blockedId },
    }),
    signal,
  });
  const { data } = await decode(response, detailsResponseSchema(dependencySchema));
  if (
    data.blocker.kind !== "task" ||
    data.blocker.id !== blockerId ||
    data.blocked.kind !== "task" ||
    data.blocked.id !== blockedId ||
    response.headers.get("ETag") !== `"${data.revision}"`
  )
    throw new PlanningDataError();
  return data;
}

export async function removeDependency(edge: DependencyDto, signal: AbortSignal, owner?: string) {
  const { id, revision } = dependencySchema.parse(edge);
  await planningResponse(`/v1/dependencies/${id}`, {
    method: "DELETE",
    ifMatch: `"${revision}"`,
    owner,
    signal,
  });
}

export async function setRoadmapTaskDates(
  view: ViewVersion,
  task: Pick<TaskDto, "id" | "projectId" | "revision">,
  dates: Pick<RoadmapDatesDto, "start" | "end">,
  signal?: AbortSignal
) {
  if (task.projectId !== view.projectId) throw new PlanningDataError();
  const taskId = taskSchema.shape.id.parse(task.id);
  const response = await planningResponse(`${viewPath(view)}/tasks/${taskId}/dates`, {
    method: "PUT",
    body: roadmapDatesSchema.parse({ ...dates, taskRevision: task.revision }),
    ifMatch: viewETag(view),
    signal,
  });
  requireViewRevision(view, response);
  return (await decode(response, roadmapDates)).data;
}

export type AggregateGrouping = "status" | "priority";
export type AggregateField = "estimate" | `number.${string}`;

export async function getViewAggregates(
  view: ViewVersion,
  {
    field,
    filter,
    groupBy,
  }: { field: AggregateField; filter?: string; groupBy?: AggregateGrouping },
  signal?: AbortSignal
) {
  const query = new URLSearchParams({ field });
  if (groupBy) query.set("groupBy", groupBy);
  if (filter !== undefined) query.set("filter", filter);
  const response = await planningResponse(`${viewPath(view)}/aggregates?${query}`, { signal });
  requireViewRevision(view, response);
  const { data } = await decode(response, aggregateDetails);
  if (data.groups.some((group) => group.kind !== groupBy)) throw new PlanningDataError();
  return data;
}

export const iterationProgressPageSize = 12;
const iterationProgressPage = listResponseSchema(iterationProgressSchema);

export async function getViewIterationProgress(
  view: ViewVersion,
  filter: string | undefined,
  offset: number,
  signal: AbortSignal
) {
  const query = new URLSearchParams({
    limit: String(iterationProgressPageSize),
    offset: String(offset),
  });
  if (filter !== undefined) query.set("filter", filter);
  const response = await planningResponse(`${viewPath(view)}/iteration-progress?${query}`, {
    signal,
  });
  requireViewRevision(view, response);
  return decode(response, iterationProgressPage);
}

export async function getProjectProgressHistory(
  project: string,
  owner: string,
  signal: AbortSignal
) {
  const response = await planningResponse(`${projectPath(project)}/progress-history`, {
    owner,
    signal,
  });
  const { data } = await decode(response, historyDetails);
  if (data.some(({ day }, index) => index > 0 && data[index - 1].day >= day))
    throw new PlanningDataError();
  return data;
}

export async function createGoal(input: CreateGoalRequest, signal?: AbortSignal) {
  const response = await planningResponse(goals, {
    method: "POST",
    body: createGoalRequestSchema.parse(input),
    signal,
  });
  return (await decode(response, goalDetails)).data;
}

export async function createProject(input: CreateProjectRequest, signal?: AbortSignal) {
  const response = await planningResponse(projects, {
    method: "POST",
    body: createProjectRequestSchema.parse(input),
    signal,
  });
  return (await decode(response, projectDetails)).data;
}

export function revisionTag({ revision }: { revision: string }) {
  return `"${taskSchema.shape.revision.parse(revision)}"`;
}

export async function patchGoal(goal: GoalDto, input: PatchGoalRequest, signal: AbortSignal) {
  const response = await planningResponse(`${goals}/${goalSchema.shape.id.parse(goal.id)}`, {
    method: "PATCH",
    body: patchGoalRequestSchema.parse(input),
    ifMatch: revisionTag(goal),
    signal,
  });
  return (await decode(response, goalDetails)).data;
}

export async function deleteGoal(goal: GoalDto, signal: AbortSignal) {
  await planningResponse(`${goals}/${goalSchema.shape.id.parse(goal.id)}`, {
    method: "DELETE",
    ifMatch: revisionTag(goal),
    signal,
  });
}

export async function patchProject(
  project: Pick<ProjectDto, "id" | "revision">,
  input: PatchProjectRequest,
  signal?: AbortSignal
) {
  const response = await planningResponse(projectPath(project.id), {
    method: "PATCH",
    body: patchProjectRequestSchema.parse(input),
    ifMatch: revisionTag(project),
    signal,
  });
  return (await decode(response, projectDetails)).data;
}

export async function deleteProject(project: ProjectDto, signal: AbortSignal) {
  await planningResponse(projectPath(project.id), {
    method: "DELETE",
    ifMatch: revisionTag(project),
    signal,
  });
}

export async function createTask(
  projectId: string,
  input: CreateTaskRequest,
  signal?: AbortSignal
) {
  const body = createTaskRequestSchema.parse(input);
  const path = projectPath(projectId);
  const ifMatch = await openProjectETag(path, signal);
  const response = await planningResponse(`${path}/tasks`, {
    method: "POST",
    body,
    ifMatch,
    signal,
  });
  return (await decode(response, taskDetails)).data;
}

async function openProjectETag(path: string, signal?: AbortSignal) {
  const project = await planningResponse(path, { signal });
  const { data } = await decode(project, projectDetails);
  if (data.archived) throw new PlanningProjectArchivedError();
  const ifMatch = project.headers.get("ETag");
  if (ifMatch !== `"${data.revision}"`) throw new PlanningDataError();

  return ifMatch;
}

export async function createView(
  projectId: string,
  input: CreateViewRequest,
  signal?: AbortSignal
) {
  const body = createViewRequestSchema.parse(input);
  const path = projectPath(projectId);
  const ifMatch = await openProjectETag(path, signal);
  const response = await planningResponse(`${path}/views`, {
    method: "POST",
    body,
    ifMatch,
    signal,
  });
  return readView(response, projectId);
}

type ViewVersion = Pick<ViewDto, "id" | "projectId" | "revision">;

function requireViewRevision(view: ViewVersion, response: Response) {
  if (response.headers.get("X-View-Revision") !== view.revision) throw new PlanningDataError();
}

function viewPath({ id, projectId }: Pick<ViewDto, "id" | "projectId">) {
  return `${projectPath(projectId)}/views/${viewSchema.shape.id.parse(id)}`;
}

function viewETag({ revision }: ViewVersion) {
  return `"${viewSchema.shape.revision.parse(revision)}"`;
}

async function readView(response: Response, projectId: string, id?: string) {
  const { data } = await decode(response, viewDetails);
  if (
    data.projectId !== projectId ||
    (id !== undefined && data.id !== id) ||
    response.headers.get("ETag") !== viewETag(data)
  )
    throw new PlanningDataError();
  return data;
}

export async function patchView(view: ViewVersion, input: PatchViewRequest, signal?: AbortSignal) {
  const response = await planningResponse(viewPath(view), {
    method: "PATCH",
    body: patchViewRequestSchema.parse(input),
    ifMatch: viewETag(view),
    signal,
  });
  return readView(response, view.projectId, view.id);
}

export async function deleteView(view: ViewVersion, signal?: AbortSignal) {
  await planningResponse(viewPath(view), { method: "DELETE", ifMatch: viewETag(view), signal });
}

export async function duplicateView(view: ViewVersion, signal?: AbortSignal) {
  const response = await planningResponse(`${viewPath(view)}/duplicate`, {
    method: "POST",
    ifMatch: viewETag(view),
    signal,
  });
  const copy = await readView(response, view.projectId);
  if (copy.id === view.id) throw new PlanningDataError();
  return copy;
}

export async function moveViewTab(
  projectRevision: string,
  view: ViewVersion,
  direction: "earlier" | "later",
  signal?: AbortSignal
) {
  await planningResponse(
    `${viewPath(view)}/move/${direction}`,
    {
      method: "POST",
      ifMatch: `"${projectSchema.shape.revision.parse(projectRevision)}"`,
      signal,
    },
    204
  );
}

export async function moveViewTask(
  view: ViewVersion,
  taskId: string,
  input: MoveTaskRequest,
  signal?: AbortSignal
) {
  const id = taskSchema.shape.id.parse(taskId);
  const response = await planningResponse(
    `${viewPath(view)}/tasks/${id}/move`,
    {
      method: "POST",
      body: moveTaskRequestSchema.parse(input),
      ifMatch: viewETag(view),
      signal,
    },
    200
  );
  return readView(response, view.projectId, view.id);
}

export async function moveViewColumn(
  view: ViewVersion & Pick<ViewDto, "boardColumnFieldId">,
  task: Pick<TaskDto, "id" | "projectId" | "revision">,
  input: MoveBoardTaskRequest,
  signal?: AbortSignal
) {
  if (
    task.projectId !== view.projectId ||
    input.fieldId !== view.boardColumnFieldId ||
    input.taskRevision !== task.revision
  )
    throw new PlanningDataError();
  const id = taskSchema.shape.id.parse(task.id);
  const response = await planningResponse(
    `${viewPath(view)}/tasks/${id}/move-column`,
    {
      method: "POST",
      body: moveBoardTaskRequestSchema.parse(input),
      ifMatch: viewETag(view),
      signal,
    },
    200
  );
  return readView(response, view.projectId, view.id);
}

type TaskScope = Pick<TaskDto, "id" | "projectId" | "parentTaskId">;

export function taskPath({ id, projectId, parentTaskId }: TaskScope) {
  const path = `${projectPath(projectId)}/tasks`;
  const task = taskSchema.shape.id.parse(id);
  return parentTaskId === null
    ? `${path}/${task}`
    : `${path}/${taskSchema.shape.id.parse(parentTaskId)}/subtasks/${task}`;
}

function subtaskPath(parent: TaskScope) {
  if (parent.parentTaskId !== null) throw new PlanningDataError();
  return `${taskPath(parent)}/subtasks`;
}

export const taskETag = revisionTag;

export async function deleteTask(task: TaskScope & Pick<TaskDto, "revision">, signal: AbortSignal) {
  await planningResponse(taskPath(task), { method: "DELETE", ifMatch: taskETag(task), signal });
}

async function readTask(response: Response, scope: Omit<TaskScope, "id">, id?: string) {
  const { data } = await decode(response, taskDetails);
  if (
    data.projectId !== scope.projectId ||
    data.parentTaskId !== scope.parentTaskId ||
    (id !== undefined && data.id !== id) ||
    data.id === scope.parentTaskId ||
    response.headers.get("ETag") !== taskETag(data)
  )
    throw new PlanningDataError();
  return data;
}

export async function getTask(task: TaskScope, signal?: AbortSignal, owner?: string) {
  const response = await planningResponse(taskPath(task), { signal, owner });
  return readTask(response, task, task.id);
}

export async function lookupTask(taskId: string, owner: string, signal: AbortSignal) {
  const id = taskSchema.shape.id.parse(taskId);
  const response = await planningResponse(`/v1/tasks/${id}`, { signal, owner });
  const { data } = await decode(response, taskDetails);
  if (data.id !== id || data.parentTaskId === id || response.headers.get("ETag") !== taskETag(data))
    throw new PlanningDataError();
  return data;
}

export async function listSubtasks(
  parent: TaskScope,
  page: Page,
  signal?: AbortSignal,
  owner?: string
) {
  const response = await planningResponse(`${subtaskPath(parent)}?${pageQuery(page)}`, {
    signal,
    owner,
  });
  return decode(response, taskList);
}

export async function createSubtask(
  parent: TaskScope & Pick<TaskDto, "revision">,
  input: CreateTaskRequest,
  signal?: AbortSignal
) {
  const response = await planningResponse(subtaskPath(parent), {
    method: "POST",
    body: createTaskRequestSchema.parse(input),
    ifMatch: taskETag(parent),
    signal,
  });
  return readTask(response, { projectId: parent.projectId, parentTaskId: parent.id });
}

export async function patchTask(
  task: TaskScope & Pick<TaskDto, "revision">,
  input: PatchTaskRequest,
  signal?: AbortSignal
) {
  const response = await planningResponse(taskPath(task), {
    method: "PATCH",
    body: patchTaskRequestSchema.parse(input),
    ifMatch: taskETag(task),
    signal,
  });
  return task.parentTaskId === null
    ? (await decode(response, taskDetails)).data
    : readTask(response, task, task.id);
}

export async function patchTasks(
  projectId: string,
  selected: TaskDto[],
  changes: Partial<Pick<TaskDto, "priority" | "status">>,
  signal: AbortSignal
) {
  const body = patchTasksRequestSchema.parse({
    ...changes,
    items: selected.map(({ id, revision }) => ({ id, revision })),
  });
  const response = await planningResponse(`${projectPath(projectId)}/tasks`, {
    method: "PATCH",
    body,
    signal,
  });
  const { items, total } = await decode(response, taskList);
  if (total !== selected.length || items.length !== total) throw new PlanningDataError();
  // The server returns lock order, regardless of table sort. No-op rows retain their revision.
  const expected = new Map(selected.map((task) => [task.id, task]));
  for (const row of items) {
    const before = expected.get(row.id);
    if (!before || row.projectId !== projectId || row.parentTaskId !== null)
      throw new PlanningDataError();
    expected.delete(row.id);
    const status = body.status ?? before.status;
    const priority = body.priority ?? before.priority;
    const changed = status !== before.status || priority !== before.priority;
    if (
      row.status !== status ||
      row.priority !== priority ||
      BigInt(row.revision) !== BigInt(before.revision) + (changed ? 1n : 0n)
    )
      throw new PlanningDataError();
  }
}
