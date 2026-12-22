import type { TaskDto, ViewDto } from "@milestones/contracts";
import { ApiError } from "@web/api/errors";
import type { LaneLimit } from "@web/planning/board-limits";
import type { BoardColumns, usePlanning } from "@web/planning/data";
import {
  InlineFieldButton,
  InlineFieldEditor,
  type InlineFields,
} from "@web/planning/inline-fields";
import { taskPriority, taskStatus } from "@web/planning/lists";
import { Assignees, type MemberNames, peopleGroups } from "@web/planning/people";
import { type OrderProps, taskPlacement, useTaskOrder } from "@web/planning/task-order";
import { ViewFieldValue, type ViewValues } from "@web/planning/view-values";
import { Board, LaneBoard } from "@web/workspace/board";
import { formatDate, type Status } from "@web/workspace/model";
import type { DragHandlers } from "@web/workspace/pointer-drag";
import { useState } from "react";

const statuses = {
  Todo: "todo",
  "In Progress": "inProgress",
  Done: "done",
} satisfies Record<Status, TaskDto["status"]>;

function swimlanes({ boardSwimlane }: ViewDto, names: MemberNames) {
  if (boardSwimlane === "none") return;
  if (boardSwimlane === "priority")
    return {
      field: "Priority",
      labels: Object.values(taskPriority).reverse(),
      of: ({ task }: { task: TaskDto }) => [taskPriority[task.priority]],
    };
  const people = peopleGroups(names);
  return { ...people, of: ({ task }: { task: TaskDto }) => people.of(task) };
}

type FieldProps = {
  inline: InlineFields;
  projection: ViewValues;
  readable: boolean;
  names: MemberNames;
};

function taskCard(
  {
    archived,
    disabled,
    edit,
    inline,
    projection,
    readable,
    names,
  }: Pick<OrderProps, "archived" | "disabled" | "edit"> & FieldProps,
  task: TaskDto,
  drag: DragHandlers
) {
  const { values, fields, watch } = projection;
  const row = values?.get(task.id);
  const visible = row?.some((value) => value !== null);
  const observation = { ref: watch, "data-view-task": watch ? task.id : undefined };
  const details = (
    <>
      <strong>{task.title}</strong>
      {task.end && <small>{formatDate(task.end)}</small>}
      <Assignees task={task} names={names} />
    </>
  );
  return (
    <>
      {!readable ? (
        <div className="task-card" {...observation}>
          {details}
        </div>
      ) : (
        <button
          type="button"
          className="task-card"
          aria-haspopup="dialog"
          disabled={disabled}
          {...observation}
          onClick={() => edit({ initial: task })}
          {...drag}
        >
          {details}
        </button>
      )}
      {visible && fields && row && (
        <div className="board-fields">
          {fields.map(
            (field, index) =>
              row[index] !== null && (
                <ViewFieldValue key={field.id} field={field} value={row[index]} />
              )
          )}
        </div>
      )}
      {!archived && <InlineFieldButton task={task} editor={inline} disabled={disabled} />}
      {inline.session?.task.id === task.id && <InlineFieldEditor editor={inline} />}
    </>
  );
}

export function ProjectBoard(props: OrderProps & { laneLimit: LaneLimit } & FieldProps) {
  const { view, tasks, archived, filtered } = props;
  const groups = swimlanes(view, props.names);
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
        groups={groups}
        busy={busy}
        laneLimit={(lane, name) =>
          props.laneLimit({ kind: "status", status: statuses[lane] }, name)
        }
        sorted={view.sort.length > 0}
        move={
          archived || filtered || groups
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
  columnId: string | null;
  task: TaskDto;
  view: ViewDto;
  board: BoardColumns;
};

export function CustomColumnBoard(
  props: Pick<OrderProps, "view" | "edit" | "archived" | "disabled" | "filtered" | "refresh"> &
    FieldProps & {
      board: BoardColumns;
      laneLimit: LaneLimit;
      moveColumn: ReturnType<typeof usePlanning>["moveColumn"];
    }
) {
  const { view, board, archived, disabled, filtered, refresh, moveColumn } = props;
  const groups = swimlanes(view, props.names);
  const [failure, setFailure] = useState<{ board: BoardColumns; message: string }>();
  const issue = failure?.board === board ? failure.message : undefined;
  const busy = disabled || Boolean(issue);
  const names = new Map(board.columns.map(({ id, name }) => [id, name]));
  const columns = [...names.keys(), noValue];
  const items = board.items.map(({ task, columnId }) => ({
    id: task.id,
    title: task.title,
    task,
    columnId,
    board,
    view,
  }));

  async function move(item: ColumnCard, destination: string, before?: string) {
    if (busy) return;
    if (item.board !== board || item.view.revision !== view.revision)
      return setFailure({ board, message: staleColumn });
    const columnId = destination === noValue ? null : destination;
    const peers = item.board.items
      .filter((row) => row.columnId === columnId)
      .map(({ task }) => task);
    const placement = taskPlacement(peers, item.id, before);
    if (placement === null) return setFailure({ board, message: staleColumn });
    if (!placement) return;
    const failed = await moveColumn(item.view, item.task, {
      fieldId: item.board.fieldId,
      fieldRevision: item.board.fieldRevision,
      taskRevision: item.task.revision,
      ...placement,
      value: columnId === null ? null : { type: item.board.type, value: columnId },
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
        groups={groups}
        columnOf={(item) => item.columnId ?? noValue}
        label={(id) => names.get(id) ?? "No Value"}
        laneLimit={(id, name) =>
          props.laneLimit(id === noValue ? { kind: "unassigned" } : { kind: board.type, id }, name)
        }
        busy={busy}
        move={
          archived || filtered || groups || view.sort.length
            ? undefined
            : (item, lane, { before }) => move(item, lane, before)
        }
        card={({ task }, drag) => taskCard(props, task, drag)}
      />
    </>
  );
}
