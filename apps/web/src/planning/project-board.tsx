import type { TaskDto, ViewDto } from "@milestones/contracts";
import { ApiError } from "@web/api/errors";
import type { BoardColumns, usePlanning } from "@web/planning/data";
import { taskStatus } from "@web/planning/lists";
import { type OrderProps, taskPlacement, useTaskOrder } from "@web/planning/task-order";
import { Board, LaneBoard } from "@web/workspace/board";
import { formatDate, type Status } from "@web/workspace/model";
import type { DragHandlers } from "@web/workspace/pointer-drag";
import { useState } from "react";

const statuses = {
  Todo: "todo",
  "In Progress": "inProgress",
  Done: "done",
} satisfies Record<Status, TaskDto["status"]>;

function taskCard(
  { archived, disabled, edit }: Pick<OrderProps, "archived" | "disabled" | "edit">,
  task: TaskDto,
  drag: DragHandlers
) {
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
}

export function ProjectBoard(props: OrderProps) {
  const { view, tasks, archived, filtered } = props;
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
        card={({ task }, drag) => taskCard(props, task, drag)}
      />
    </>
  );
}

const noValue = "no-value";
const staleColumn = "The board changed. Refresh to review the current order.";

function columnFailure(error: unknown) {
  return error instanceof ApiError && [404, 409, 412].includes(error.status)
    ? staleColumn
    : "Couldn’t confirm the move. Refresh to check the current order.";
}

type ColumnCard = {
  id: string;
  title: string;
  optionId: string | null;
  task: TaskDto;
  view: ViewDto;
  board: BoardColumns;
};

export function SelectColumnBoard(
  props: Pick<OrderProps, "view" | "edit" | "archived" | "disabled" | "filtered" | "refresh"> & {
    board: BoardColumns;
    moveColumn: ReturnType<typeof usePlanning>["moveColumn"];
  }
) {
  const { view, board, archived, disabled, filtered, refresh, moveColumn } = props;
  const [failure, setFailure] = useState<{ board: BoardColumns; message: string }>();
  const issue = failure?.board === board ? failure.message : undefined;
  const busy = disabled || Boolean(issue);
  const options = new Map(board.options.map(({ id, name }) => [id, name]));
  const columns = [...options.keys(), noValue];
  const items = board.items.map(({ task, optionId }) => ({
    id: task.id,
    title: task.title,
    task,
    optionId,
    board,
    view,
  }));

  async function move(item: ColumnCard, destination: string, before?: string) {
    if (busy) return;
    if (item.board !== board || item.view.revision !== view.revision)
      return setFailure({ board, message: staleColumn });
    const optionId = destination === noValue ? null : destination;
    const peers = item.board.items
      .filter((row) => row.optionId === optionId)
      .map(({ task }) => task);
    const placement = taskPlacement(peers, item.id, before);
    if (placement === null) return setFailure({ board, message: staleColumn });
    if (!placement) return;
    const failed = await moveColumn(item.view, item.task, {
      fieldId: item.board.fieldId,
      fieldRevision: item.board.fieldRevision,
      taskRevision: item.task.revision,
      ...placement,
      value: optionId === null ? null : { type: "singleSelect", value: optionId },
    });
    if (failed) setFailure({ board, message: columnFailure(failed.error) });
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
      <LaneBoard
        items={items}
        columns={columns}
        columnOf={(item) => item.optionId ?? noValue}
        label={(id) => options.get(id) ?? "No Value"}
        busy={busy}
        move={
          archived || filtered || view.sort.length
            ? undefined
            : (item, lane, { before }) => move(item, lane, before)
        }
        card={({ task }, drag) => taskCard(props, task, drag)}
      />
    </>
  );
}
