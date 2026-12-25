import {
  createTaskCommentSchema,
  detailsResponseSchema,
  taskCommentSchema,
  taskSchema,
} from "@milestones/contracts";
import { decode, planningResponse, projectPath, readPage } from "@web/api/planning";
import { z } from "zod";

export type CommentScope = {
  owner: string;
  project: string;
  task: string;
};

const detail = detailsResponseSchema(taskCommentSchema);
const identity = z.object({
  id: taskCommentSchema.shape.id,
  authorId: taskCommentSchema.shape.authorId,
});

function threadPath({ project, task }: CommentScope) {
  return `${projectPath(project)}/tasks/${taskSchema.shape.id.parse(task).toLowerCase()}/comments`;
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
  const hidden = new Map<string, z.infer<typeof identity>>();
  const page = await readPage(response, taskCommentSchema, (row) => {
    const result = identity.safeParse(row);
    if (result.success) hidden.set(result.data.id, result.data);
  });
  for (const item of page.items) hidden.delete(item.id);
  return { ...page, hidden: [...hidden.values()] };
}

export async function deleteTaskComment(scope: CommentScope, id: string, signal: AbortSignal) {
  const path = `${threadPath(scope)}/${taskCommentSchema.shape.id.parse(id)}`;
  await planningResponse(path, { method: "DELETE", owner: scope.owner, signal });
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
