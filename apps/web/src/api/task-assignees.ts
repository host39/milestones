import {
  detailsResponseSchema,
  setTaskAssigneeSchema,
  taskAssignmentSchema,
  taskSchema,
} from "@milestones/contracts";
import { decode, planningResponse, projectPath } from "@web/api/planning";

export type AssignmentScope = {
  owner: string;
  project: string;
  task: string;
};

const assignment = detailsResponseSchema(taskAssignmentSchema);

function assignmentPath({ project, task }: AssignmentScope) {
  return `${projectPath(project)}/tasks/${taskSchema.shape.id.parse(task).toLowerCase()}/assignee`;
}

export async function readTaskAssignment(
  scope: AssignmentScope,
  limit: number,
  offset: number,
  signal: AbortSignal
) {
  const query = new URLSearchParams({ limit: String(limit), offset: String(offset) });
  const response = await planningResponse(`${assignmentPath(scope)}?${query}`, {
    owner: scope.owner,
    signal,
  });
  return (await decode(response, assignment)).data;
}

export async function changeTaskAssignee(
  scope: AssignmentScope,
  assignee: string | null,
  signal: AbortSignal
) {
  await planningResponse(
    assignmentPath(scope),
    {
      method: assignee === null ? "DELETE" : "PUT",
      body: assignee === null ? undefined : setTaskAssigneeSchema.parse({ assigneeId: assignee }),
      owner: scope.owner,
      signal,
    },
    204
  );
}
