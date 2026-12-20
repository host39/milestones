import {
  detailsResponseSchema,
  listResponseSchema,
  sharedProjectSchema,
} from "@milestones/contracts";
import { ApiError } from "@web/api/errors";
import { decode, planningResponse, projectPath } from "@web/api/planning";
import { z } from "zod";

export const shareAccountId = z.uuidv7();
const summary = detailsResponseSchema(sharedProjectSchema);
const sharedList = listResponseSchema(sharedProjectSchema);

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

export async function changeProjectReader(
  project: string,
  reader: string,
  owner: string,
  method: "PUT" | "DELETE",
  signal: AbortSignal
) {
  const path = `${projectPath(project)}/readers/${shareAccountId.parse(reader)}`;
  await planningResponse(path, { method, owner, signal }, 204);
}

export function needsShareSession(error: unknown) {
  return (
    error instanceof ApiError &&
    (error.status === 401 || error.status === 403 || error.code === "ACCOUNT_CHANGED")
  );
}
