import type { MoveTaskRequest, TaskDto, ViewDto } from "@milestones/contracts";
import { ApiError } from "@web/api/errors";
import type { usePlanning } from "@web/planning/data";
import type { TaskEdit } from "@web/planning/task-editor";
import { viewLayouts } from "@web/planning/view-layout";
import { useState } from "react";

export type OrderProps = {
  view: ViewDto;
  tasks: TaskDto[];
  edit: (draft: TaskEdit) => void;
  changeTask: ReturnType<typeof usePlanning>["changeTask"];
  moveTask: ReturnType<typeof usePlanning>["moveTask"];
  refresh: () => void;
  archived: boolean;
  disabled: boolean;
  filtered: boolean;
};

// Keep the revisions and neighbors from the same render as the pointer press.
export type MoveSource = Pick<OrderProps, "view" | "tasks"> & { task: TaskDto };

function moveInput(
  { task, tasks }: MoveSource,
  before?: string,
  status?: TaskDto["status"]
): MoveTaskRequest | null | undefined {
  const target = status ? tasks.filter((item) => item.status === status) : tasks;
  const from = target.findIndex((item) => item.id === task.id);
  const neighbors = target.filter((item) => item.id !== task.id);
  const index = before ? neighbors.findIndex((item) => item.id === before) : neighbors.length;
  if (index < 0) return null;
  if (from === index) return;
  return {
    taskRevision: task.revision,
    previousId: neighbors[index - 1]?.id ?? null,
    nextId: neighbors[index]?.id ?? null,
    ...(status && status !== task.status && { status }),
  };
}

export function useTaskOrder({
  tasks,
  view,
  moveTask,
  changeTask,
  edit,
  disabled,
  archived,
  filtered,
  refresh,
}: OrderProps) {
  const [failure, setFailure] = useState<{ tasks: TaskDto[]; message: string }>();
  const issue = failure?.tasks === tasks ? failure.message : undefined;
  const busy = disabled || Boolean(issue);
  const staleMove = `The ${view.layout} changed. Refresh to review the current order.`;

  async function changeLane(item: MoveSource, status?: TaskDto["status"]) {
    if (item.view.revision !== view.revision) return setFailure({ tasks, message: staleMove });
    if (!status || status === item.task.status) return;
    const failed = await changeTask(item.task, { status });
    if (failed) edit(failed);
  }

  async function move(item: MoveSource, before?: string, status?: TaskDto["status"]) {
    if (busy || archived || filtered || view.id !== item.view.id) return;
    if (view.sort.length) return changeLane(item, status);
    const input = moveInput(item, before, status);
    if (input === null) return setFailure({ tasks, message: staleMove });
    if (!input) return;
    const failed = await moveTask(item.view, item.task, input);
    if (failed) {
      const { error } = failed;
      const stale = error instanceof ApiError && [404, 409, 412].includes(error.status);
      setFailure({
        tasks,
        message: stale
          ? staleMove
          : "Couldn’t confirm the move. Refresh to check the current order.",
      });
    }
  }

  const notice = issue && (
    <div role="alert" className="empty">
      {issue}
      <button type="button" className="control" disabled={disabled} onClick={refresh}>
        Refresh {viewLayouts[view.layout].label}
      </button>
    </div>
  );
  return { busy, move, notice };
}
