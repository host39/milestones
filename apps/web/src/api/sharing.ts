import {
  detailsResponseSchema,
  listResponseSchema,
  type PatchSharedTaskRequest,
  patchSharedTaskSchema,
  projectReaderSchema,
  sharedProjectSchema,
  sharedTaskSchema,
} from "@milestones/contracts";
import { ApiError } from "@web/api/errors";
import { decode, planningResponse, projectPath } from "@web/api/planning";
import { z } from "zod";

export const shareAccountId = z.uuidv7();
const summary = detailsResponseSchema(sharedProjectSchema);
const sharedList = listResponseSchema(sharedProjectSchema);
const readerList = listResponseSchema(projectReaderSchema);
const taskList = listResponseSchema(sharedTaskSchema);
const taskDetails = detailsResponseSchema(sharedTaskSchema);
const version = z.string().regex(/^"[1-9][0-9]{0,18}"$/);

export function sharedProjectPath(project: string) {
  return `/shared-projects/${shareAccountId.parse(project).toLowerCase()}`;
}

export async function readSharedProject(project: string, owner: string, signal: AbortSignal) {
  const response = await planningResponse(`/v1${sharedProjectPath(project)}`, { owner, signal });
  const { data } = await decode(response, summary);
  if (data.id !== project.toLowerCase()) throw new Error("Unexpected shared project");
  return data;
}

export async function listSharedProjects(
  owner: string,
  limit: number,
  offset: number,
  signal: AbortSignal
) {
  const query = new URLSearchParams({ limit: String(limit), offset: String(offset) });
  const response = await planningResponse(`/v1/shared-projects?${query}`, { owner, signal });
  return decode(response, sharedList);
}

export async function listSharedTasks(
  project: string,
  owner: string,
  limit: number,
  offset: number,
  signal: AbortSignal
) {
  const query = new URLSearchParams({
    limit: String(limit),
    offset: String(offset),
    includeAssignees: "true",
  });
  const response = await planningResponse(`/v1${sharedProjectPath(project)}/tasks?${query}`, {
    owner,
    signal,
  });
  const canEdit = response.headers.get("X-Milestones-Shared-Write") === "1";
  return { ...(await decode(response, taskList)), canEdit };
}

function sharedTaskPath(project: string, task: string) {
  return `/v1${sharedProjectPath(project)}/tasks/${shareAccountId.parse(task).toLowerCase()}`;
}

async function decodeSharedTask(response: Response, task: string) {
  const { data } = await decode(response, taskDetails);
  if (data.id !== task.toLowerCase()) throw new Error("Unexpected shared task");
  return { data, etag: version.parse(response.headers.get("ETag")) };
}

export async function readSharedTask(
  project: string,
  task: string,
  owner: string,
  signal: AbortSignal
) {
  return decodeSharedTask(
    await planningResponse(sharedTaskPath(project, task), { owner, signal }),
    task
  );
}

export async function saveSharedTask(
  project: string,
  task: string,
  owner: string,
  etag: string,
  patch: PatchSharedTaskRequest,
  signal: AbortSignal
) {
  const response = await planningResponse(sharedTaskPath(project, task), {
    method: "PATCH",
    owner,
    ifMatch: version.parse(etag),
    body: patchSharedTaskSchema.parse(patch),
    signal,
  });
  return decodeSharedTask(response, task);
}

export async function listProjectReaders(
  project: string,
  owner: string,
  limit: number,
  offset: number,
  signal: AbortSignal
) {
  const query = new URLSearchParams({ limit: String(limit), offset: String(offset) });
  const response = await planningResponse(`${projectPath(project)}/readers?${query}`, {
    owner,
    signal,
  });
  return decode(response, readerList);
}

export type ReaderGrant = "summary" | "tasks" | "write";
export type ReaderChange = ReaderGrant | "revoke";

export async function changeProjectReader(
  project: string,
  reader: string,
  owner: string,
  change: ReaderChange,
  signal: AbortSignal
) {
  const path = `${projectPath(project)}/readers/${shareAccountId.parse(reader)}`;
  const destination = change === "tasks" || change === "write" ? `${path}/${change}` : path;
  const method = change === "revoke" ? "DELETE" : "PUT";
  await planningResponse(destination, { method, owner, signal }, 204);
}

export function needsShareSession(error: unknown) {
  return (
    error instanceof ApiError &&
    (error.status === 401 || error.status === 403 || error.code === "ACCOUNT_CHANGED")
  );
}
