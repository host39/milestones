import {
  type AttachmentDto,
  activitySchema,
  attachmentSchema,
  detailsResponseSchema,
  type LabelAssignmentDto,
  type LabelDto,
  labelAssignmentSchema,
  labelSchema,
  listResponseSchema,
  type TaskDto,
} from "@milestones/contracts";
import { decode, planningResponse, projectPath, revisionTag, taskPath } from "@web/api/planning";

type Page = { limit: number; offset: number };
type Request = { owner: string; signal: AbortSignal };

const labelList = listResponseSchema(labelSchema);
const labelDetails = detailsResponseSchema(labelSchema);
const assignmentList = listResponseSchema(labelAssignmentSchema);
const assignmentDetails = detailsResponseSchema(labelAssignmentSchema);
const fileList = listResponseSchema(attachmentSchema);
const fileDetails = detailsResponseSchema(attachmentSchema);
const activityList = listResponseSchema(activitySchema);
const uploadTimeoutMs = 10 * 60 * 1000;

const query = ({ limit, offset }: Page) => `limit=${limit}&offset=${offset}`;

export async function listAvailableLabels(task: TaskDto, page: Page, request: Request) {
  const path = `${projectPath(task.projectId)}/available-labels?${query(page)}`;
  return decode(await planningResponse(path, request), labelList);
}

export async function listTaskLabels(task: TaskDto, page: Page, request: Request) {
  const path = `${taskPath(task)}/label-assignments?${query(page)}`;
  return decode(await planningResponse(path, request), assignmentList);
}

export async function createLabel(
  projectId: string,
  name: string,
  color: LabelDto["color"],
  request: Request
) {
  const response = await planningResponse("/v1/labels", {
    ...request,
    method: "POST",
    body: { projectId, name, color },
  });
  return (await decode(response, labelDetails)).data;
}

export async function assignLabel(task: TaskDto, labelId: string, request: Request) {
  const response = await planningResponse(`${taskPath(task)}/label-assignments`, {
    ...request,
    method: "POST",
    body: { labelId },
  });
  return (await decode(response, assignmentDetails)).data;
}

export async function unassignLabel(
  task: TaskDto,
  assignment: LabelAssignmentDto,
  request: Request
) {
  await planningResponse(`${taskPath(task)}/label-assignments/${assignment.id}`, {
    ...request,
    method: "DELETE",
    ifMatch: revisionTag(assignment),
  });
}

export function filePath(task: TaskDto, file: Pick<AttachmentDto, "id">) {
  return `${taskPath(task)}/attachments/${file.id}`;
}

export function fileUrl(task: TaskDto, file: AttachmentDto) {
  return `/web/api${filePath(task, file)}`;
}

export async function listFiles(task: TaskDto, page: Page, request: Request) {
  const path = `${taskPath(task)}/attachments?${query(page)}`;
  return decode(await planningResponse(path, request), fileList);
}

export async function uploadFile(task: TaskDto, file: File, request: Request) {
  const body = new FormData();
  body.set("file", file);
  const response = await planningResponse(`${taskPath(task)}/attachments`, {
    ...request,
    method: "POST",
    body,
    timeoutMs: uploadTimeoutMs,
  });
  return (await decode(response, fileDetails)).data;
}

export async function deleteFile(task: TaskDto, file: AttachmentDto, request: Request) {
  await planningResponse(filePath(task, file), {
    ...request,
    method: "DELETE",
    ifMatch: revisionTag(file),
  });
}

/** The newest changes first. The server lists them oldest first. */
export async function listRecentActivity(task: TaskDto, limit: number, request: Request) {
  const path = `${taskPath(task)}/activity`;
  const read = async (offset: number) =>
    decode(await planningResponse(`${path}?${query({ limit, offset })}`, request), activityList);
  const first = await read(0);
  const last = first.total > limit ? await read(first.total - limit) : first;
  return last.items.reverse();
}
