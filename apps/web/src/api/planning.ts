import {
  type CreateGoalRequest,
  type CreateProjectRequest,
  type CreateTaskRequest,
  createGoalRequestSchema,
  createProjectRequestSchema,
  createTaskRequestSchema,
  detailsResponseSchema,
  goalSchema,
  listResponseSchema,
  type PatchTaskRequest,
  patchTaskRequestSchema,
  projectSchema,
  type TaskDto,
  taskSchema,
} from "@milestones/contracts";
import { type BrowserOptions, browserFetch } from "@web/api/browser";
import { readError } from "@web/api/errors";
import type { ZodType } from "zod";

type Page = {
  limit: number;
  offset: number;
};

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
const goalList = listResponseSchema(goalSchema);
const projectList = listResponseSchema(projectSchema);
const taskList = listResponseSchema(taskSchema);
const goalDetails = detailsResponseSchema(goalSchema);
const projectDetails = detailsResponseSchema(projectSchema);
const taskDetails = detailsResponseSchema(taskSchema);

function pageQuery({ limit, offset }: Page) {
  return new URLSearchParams({ limit: String(limit), offset: String(offset) });
}

function projectPath(id: string) {
  return `${projects}/${projectSchema.shape.id.parse(id)}`;
}

async function planningResponse(path: string, options: BrowserOptions) {
  const response = await browserFetch(path, options);
  if (!response.ok) throw await readError(response);
  if (response.status !== (options.method === "POST" ? 201 : 200)) throw new PlanningDataError();
  return response;
}

async function decode<T>(response: Response, schema: ZodType<T>): Promise<T> {
  const data: unknown = await response.json().catch((error: unknown) => {
    if (error instanceof SyntaxError) throw new PlanningDataError();
    throw error;
  });
  const result = schema.safeParse(data);
  if (!result.success) throw new PlanningDataError();
  return result.data;
}

export async function listGoals(page: Page, signal?: AbortSignal) {
  const response = await planningResponse(`${goals}?${pageQuery(page)}`, { signal });
  return decode(response, goalList);
}

export async function listProjects(page: Page & { archived?: boolean }, signal?: AbortSignal) {
  const query = pageQuery(page);
  if (page.archived !== undefined) query.set("archived", String(page.archived));
  const response = await planningResponse(`${projects}?${query}`, { signal });
  return decode(response, projectList);
}

export async function listTasks(projectId: string, page: Page, signal?: AbortSignal) {
  const response = await planningResponse(`${projectPath(projectId)}/tasks?${pageQuery(page)}`, {
    signal,
  });
  return decode(response, taskList);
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

export async function createTask(
  projectId: string,
  input: CreateTaskRequest,
  signal?: AbortSignal
) {
  const body = createTaskRequestSchema.parse(input);
  const path = projectPath(projectId);
  const project = await planningResponse(path, { signal });
  const { data } = await decode(project, projectDetails);
  if (data.archived) throw new PlanningProjectArchivedError();
  const ifMatch = project.headers.get("ETag");
  if (ifMatch !== `"${data.revision}"`) throw new PlanningDataError();

  const response = await planningResponse(`${path}/tasks`, {
    method: "POST",
    body,
    ifMatch,
    signal,
  });
  return (await decode(response, taskDetails)).data;
}

export async function patchTask(
  task: Pick<TaskDto, "id" | "projectId" | "revision">,
  input: PatchTaskRequest,
  signal?: AbortSignal
) {
  const path = projectPath(task.projectId);
  const taskId = taskSchema.shape.id.parse(task.id);
  const revision = taskSchema.shape.revision.parse(task.revision);
  const response = await planningResponse(`${path}/tasks/${taskId}`, {
    method: "PATCH",
    body: patchTaskRequestSchema.parse(input),
    ifMatch: `"${revision}"`,
    signal,
  });
  return (await decode(response, taskDetails)).data;
}
