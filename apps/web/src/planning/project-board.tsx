import type { MoveTaskRequest, TaskDto, ViewDto } from "@milestones/contracts";
import { ApiError } from "@web/api/errors";
import type { usePlanning } from "@web/planning/data";
import { taskStatus } from "@web/planning/lists";
import type { TaskEdit } from "@web/planning/task-editor";
import { Board, type Placement } from "@web/workspace/board";
import { formatDate, type Status } from "@web/workspace/model";
import { useState } from "react";

const statuses = {
  Todo: "todo",
  "In Progress": "inProgress",
  Done: "done",
} satisfies Record<Status, TaskDto["status"]>;

type Props = {
  view: ViewDto;
  tasks: TaskDto[];
  edit: (draft: TaskEdit) => void;
  moveTask: ReturnType<typeof usePlanning>["moveTask"];
  refresh: () => void;
  archived: boolean;
  disabled: boolean;
};

type BoardItem = {
  id: string;
  title: string;
  status: Status;
  task: TaskDto;
  view: ViewDto;
  tasks: TaskDto[];
};

function moveInput(
  { task, tasks }: BoardItem,
  lane: Status,
  { before }: Placement
): MoveTaskRequest | null | undefined {
  const status = statuses[lane];
  const target = tasks.filter((item) => item.status === status);
  const from = target.findIndex((item) => item.id === task.id);
  const neighbors = target.filter((item) => item.id !== task.id);
  const index = before ? neighbors.findIndex((item) => item.id === before) : neighbors.length;
  if (index < 0) return null;
  if (from === index) return;
  return {
    taskRevision: task.revision,
    previousId: neighbors[index - 1]?.id ?? null,
    nextId: neighbors[index]?.id ?? null,
    ...(status !== task.status && { status }),
  };
}

const staleMove = "The board changed. Refresh to review the current order.";

export function ProjectBoard({ view, tasks, edit, moveTask, refresh, archived, disabled }: Props) {
  const [failure, setFailure] = useState<{ tasks: TaskDto[]; message: string }>();
  const issue = failure?.tasks === tasks ? failure.message : undefined;
  const items = tasks.map((task) => ({
    id: task.id,
    title: task.title,
    status: taskStatus[task.status],
    task,
    view,
    tasks,
  }));

  async function move(item: BoardItem, lane: Status, place: Placement) {
    const input = moveInput(item, lane, place);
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

  return (
    <>
      {issue && (
        <div role="alert" className="empty">
          {issue}
          <button type="button" className="control" disabled={disabled} onClick={refresh}>
            Refresh Board
          </button>
        </div>
      )}
      <Board
        items={items}
        busy={disabled || Boolean(issue)}
        move={archived ? undefined : move}
        card={({ task }, drag) => {
          const details = (
            <>
              <strong>{task.title}</strong>
              {task.end && <small>{formatDate(task.end)}</small>}
            </>
          );
          return archived ? (
            <div className="task-card">{details}</div>
          ) : (
            <button
              type="button"
              className="task-card"
              aria-haspopup="dialog"
              disabled={disabled}
              onClick={() => edit({ initial: task })}
              {...drag}
            >
              {details}
            </button>
          );
        }}
      />
    </>
  );
}
