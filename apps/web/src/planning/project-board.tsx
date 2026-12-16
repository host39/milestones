import type { TaskDto } from "@milestones/contracts";
import { taskStatus } from "@web/planning/lists";
import { type OrderProps, useTaskOrder } from "@web/planning/task-order";
import { Board } from "@web/workspace/board";
import { formatDate, type Status } from "@web/workspace/model";

const statuses = {
  Todo: "todo",
  "In Progress": "inProgress",
  Done: "done",
} satisfies Record<Status, TaskDto["status"]>;

export function ProjectBoard(props: OrderProps) {
  const { view, tasks, edit, archived, disabled, filtered } = props;
  const { busy, move, notice } = useTaskOrder(props);
  const items = tasks.map((task) => ({
    id: task.id,
    title: task.title,
    status: taskStatus[task.status],
    task,
    view,
    tasks,
  }));

  return (
    <>
      {notice}
      <Board
        items={items}
        busy={busy}
        sorted={view.sort.length > 0}
        move={
          archived || filtered
            ? undefined
            : (item, lane, { before }) => move(item, before, statuses[lane])
        }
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
