import {
  createTaskCommentSchema,
  detailsResponseSchema,
  listResponseSchema,
  taskCommentSchema,
  taskSchema,
} from "@milestones/contracts";
import { decode, planningResponse, projectPath } from "@web/api/planning";
import { sharedProjectPath } from "@web/api/sharing";

export type CommentScope = {
  owner: string;
  project: string;
  task: string;
  shared?: boolean;
};

const thread = listResponseSchema(taskCommentSchema);
const detail = detailsResponseSchema(taskCommentSchema);

function threadPath({ project, task, shared }: CommentScope) {
  const root = shared ? `/v1${sharedProjectPath(project)}` : projectPath(project);
  return `${root}/tasks/${taskSchema.shape.id.parse(task).toLowerCase()}/comments`;
}

export async function listTaskComments(
  scope: CommentScope,
  limit: number,
  offset: number,
  signal: AbortSignal
) {
  const query = new URLSearchParams({ limit: String(limit), offset: String(offset) });
  const response = await planningResponse(`${threadPath(scope)}?${query}`, {
    owner: scope.owner,
    signal,
  });
  return decode(response, thread);
}

export async function postTaskComment(scope: CommentScope, body: string, signal: AbortSignal) {
  const response = await planningResponse(threadPath(scope), {
    method: "POST",
    owner: scope.owner,
    signal,
    body: createTaskCommentSchema.parse({ body }),
  });
  const { data } = await decode(response, detail);
  if (data.authorId !== scope.owner.toLowerCase()) throw new Error("Unexpected comment author");
  return data;
}
