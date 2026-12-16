import type { TaskDto } from "@milestones/contracts";
import type { usePlanning } from "@web/planning/data";
import { taskStatus } from "@web/planning/lists";
import type { TaskEdit } from "@web/planning/task-editor";
import { Board } from "@web/workspace/board";
import { formatDate, type Status } from "@web/workspace/model";

const statuses = {
  Todo: "todo",
  "In Progress": "inProgress",
  Done: "done",
} satisfies Record<Status, TaskDto["status"]>;

type Props = {
  tasks: TaskDto[];
  edit: (draft: TaskEdit) => void;
  changeTask: ReturnType<typeof usePlanning>["changeTask"];
  archived: boolean;
  disabled: boolean;
};

function boardCard(task: TaskDto) {
  return { id: task.id, title: task.title, status: taskStatus[task.status], task };
}

export function ProjectBoard({ tasks, edit, changeTask, archived, disabled }: Props) {
  async function move({ task }: ReturnType<typeof boardCard>, lane: Status) {
    const status = statuses[lane];
    if (status === task.status) return;
    const failed = await changeTask(task, { status });
    if (failed) edit(failed);
  }

  return (
    <Board
      items={tasks.map(boardCard)}
      sorted
      busy={disabled}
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
  );
}
