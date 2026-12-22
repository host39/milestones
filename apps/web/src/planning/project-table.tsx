import type { NumberStatsDto, TaskDto, ViewDto } from "@milestones/contracts";
import type { AggregateGrouping } from "@web/api/planning";
import { formatSummaryNumber } from "@web/planning/aggregate-display";
import type { TaskGroup } from "@web/planning/create";
import type { usePlanning } from "@web/planning/data";
import { InDisplay } from "@web/planning/display-menu";
import {
  InlineFieldButton,
  InlineFieldEditor,
  type InlineFields,
} from "@web/planning/inline-fields";
import { taskPriority, taskStatus } from "@web/planning/lists";
import { Assignees, type MemberNames, peopleGroups } from "@web/planning/people";
import { SubtaskRows, useSubtaskRows } from "@web/planning/subtasks";
import { tableColumns, useTableWidths } from "@web/planning/table-column-widths";
import { TableTaskChoice } from "@web/planning/table-task-choice";
import { type BulkAccess, TaskBulkEditor, useTaskSelection } from "@web/planning/task-bulk-editor";
import { type MoveSource, type OrderProps, useTaskOrder } from "@web/planning/task-order";
import type { TableSummary } from "@web/planning/view-summary";
import { ViewFieldValue, type ViewValues } from "@web/planning/view-values";
import { Progress } from "@web/workspace/controls";
import { formatDate } from "@web/workspace/model";
import { type DragPosition, usePointerDrag } from "@web/workspace/pointer-drag";
import { ChevronDown, GripVertical, Plus } from "lucide-react";
import { type CSSProperties, Fragment, type ReactNode, useRef, useState } from "react";
import { useSearchParams } from "react-router-dom";

type Target = { before?: string };
type Preview = { item: MoveSource; point: DragPosition; target?: Target };
const largeTableRows = 100;

type RowGrouping = AggregateGrouping | "assignee";

function rowGroups(field: RowGrouping, names: MemberNames) {
  if (field === "status")
    return {
      labels: Object.values(taskStatus),
      of: (task: TaskDto) => [taskStatus[task.status]],
    };
  if (field === "priority")
    return {
      labels: Object.values(taskPriority).reverse(),
      of: (task: TaskDto) => [taskPriority[task.priority]],
    };
  return peopleGroups(names);
}

function groupTasks(tasks: TaskDto[], field: RowGrouping, names: MemberNames) {
  const { labels, of } = rowGroups(field, names);
  const groups = new Map<string, TaskDto[]>();
  for (const task of tasks)
    for (const title of of(task)) {
      const group = groups.get(title);
      if (group) group.push(task);
      else groups.set(title, [task]);
    }
  return labels.flatMap((title) => {
    const items = groups.get(title);
    return items ? [{ title, items, key: field === "assignee" ? title : items[0][field] }] : [];
  });
}

type RowColumn = { id: string; span?: number };

function unloadedColumns(columns: readonly RowColumn[], customFields: readonly string[]) {
  const cells: RowColumn[] = [];
  for (const { id } of columns) {
    if (!customFields.includes(id)) {
      cells.push({ id });
      continue;
    }
    // Keep the grid aligned without mounting every custom cell on unloaded rows.
    const previous = cells.at(-1);
    if (previous?.span) previous.span++;
    else cells.push({ id, span: 1 });
  }
  return cells;
}

function renderCells(
  columns: readonly RowColumn[],
  unloaded: readonly RowColumn[],
  hasValues: boolean,
  value: (id: string) => ReactNode
) {
  return (hasValues ? columns : unloaded).map(({ id, span }) => (
    <Fragment key={id}>
      {span ? (
        <span className="view-field-value" data-unset style={{ gridColumn: `span ${span}` }} />
      ) : (
        value(id)
      )}
    </Fragment>
  ));
}

type Props = Omit<OrderProps, "refresh"> &
  BulkAccess & {
    readable: boolean;
    configurable: boolean;
    names: MemberNames;
    inline: InlineFields;
    projection: ViewValues;
    owner: string;
    expire: () => void;
    addTask: (group?: TaskGroup) => void;
    grouping: ReturnType<typeof useTableGrouping>;
    summary?: TableSummary;
    saveWidths: ReturnType<typeof usePlanning>["saveWidths"];
  };

function targetAt(
  table: HTMLElement | null,
  item: MoveSource,
  { x, y }: DragPosition
): Target | undefined {
  const row = document.elementFromPoint(x, y)?.closest<HTMLElement>("[data-task-row]");
  if (!row || !table?.contains(row) || row.dataset.taskRow === item.task.id) return;
  const box = row.getBoundingClientRect();
  const adjacent = row.nextElementSibling;
  const next = adjacent?.matches(".table-subtasks") ? adjacent.nextElementSibling : adjacent;
  const before =
    y < box.top + box.height / 2
      ? row.dataset.taskRow
      : (next?.getAttribute("data-task-row") ?? undefined);
  if (before !== item.task.id) return { before };
}

export function ProjectTable(props: Props) {
  const { tasks, view, edit, disabled, archived, filtered, inline, projection } = props;
  const { fields, values, watch } = projection;
  const columns = tableColumns(
    fields ?? view.visibleFieldIds.map((id) => ({ id, title: "" })),
    view.tableColumns
  );
  const unloaded = unloadedColumns(columns, view.visibleFieldIds);
  const fieldPositions = new Map(fields?.map((field, index) => [field.id, { field, index }]));
  const { busy, move, notice } = useTaskOrder(props);
  const table = useRef<HTMLElement>(null);
  const [preview, setPreview] = useState<Preview>();
  const [menu, setMenu] = useState<string>();
  const [expanded, setExpanded] = useState<string>();
  const { groupBy, updateGroup } = props.grouping;
  const locked = Boolean(preview ?? inline.session ?? busy);
  const selection = useTaskSelection(props, locked);
  const selecting = selection.active;
  const widths = useTableWidths({
    view,
    saveWidths: props.saveWidths,
    refresh: props.refresh,
    writeAccess: props.writeAccess,
    archived: !props.configurable,
    disabled: disabled || selecting || locked,
  });
  const tracks = columns.map(widths.width);
  const editable = !archived && !selecting;
  const readable = props.readable && !selecting;
  const movable = editable && !filtered && !groupBy && view.sort.length === 0 && tasks.length > 1;
  const moving = movable && !busy;
  const target = moving ? preview?.target : undefined;
  const { handlers: drag, cancel: cancelDrag } = usePointerDrag<MoveSource>({
    preview(item, point) {
      setMenu(undefined);
      if (point.y < 40 || point.y > window.innerHeight - 40)
        window.scrollBy({ top: point.y < 40 ? -24 : 24 });
      setPreview({ item, point, target: targetAt(table.current, item, point) });
    },
    drop(item, point) {
      const placement = targetAt(table.current, item, point);
      if (placement) void move(item, placement.before);
    },
    clear: () => setPreview(undefined),
  });

  async function step(index: number, direction: -1 | 1) {
    if (busy || preview || !tasks[index + direction]) return;
    const task = tasks[index];
    setMenu(undefined);
    const before = tasks[direction === -1 ? index - 1 : index + 2]?.id;
    await move({ task, tasks, view }, before);
    requestAnimationFrame(() => {
      table.current?.querySelector<HTMLButtonElement>(`[data-row-grip="${task.id}"]`)?.focus();
    });
  }

  function rowGrip(task: TaskDto, index: number) {
    if (!movable) return null;
    return (
      <button
        type="button"
        className="icon-button row-grip"
        data-row-grip={task.id}
        aria-label={`Move ${task.title}`}
        aria-keyshortcuts="ArrowUp ArrowDown"
        aria-description={`Row ${index + 1} of ${tasks.length}. Use up or down arrows to move.`}
        aria-expanded={!busy && menu === task.id}
        aria-disabled={busy || undefined}
        title="Drag or use the up and down arrow keys"
        {...drag({ task, tasks, view })}
        onClick={() => {
          if (!busy) setMenu(menu === task.id ? undefined : task.id);
        }}
        onKeyDown={(event) => {
          if (event.key === "Escape") setMenu(undefined);
          if (event.key !== "ArrowUp" && event.key !== "ArrowDown") return;
          event.preventDefault();
          if (!event.repeat) void step(index, event.key === "ArrowUp" ? -1 : 1);
        }}
      >
        <GripVertical size={16} aria-hidden />
      </button>
    );
  }

  function renderTask(task: TaskDto, index: number, disclosure: ReactNode) {
    const check = selection.check(task);
    const row = values?.get(task.id);
    const title = (
      <div className="task-cell">
        {check && (
          <label className="task-check">
            <input type="checkbox" aria-label={`Select ${task.title}`} {...check} />
          </label>
        )}
        {rowGrip(task, index)}
        {!readable ? (
          <strong>{task.title}</strong>
        ) : (
          <button
            type="button"
            className="task-name"
            aria-haspopup="dialog"
            disabled={disabled}
            onClick={() => edit({ initial: task })}
          >
            {task.title}
          </button>
        )}
        <Assignees task={task} names={props.names} />
        {moving && menu === task.id && <RowMoves index={index} total={tasks.length} step={step} />}
        <InlineFieldButton task={task} editor={inline} disabled={busy} hidden={!editable} />
        {disclosure}
      </div>
    );

    function cell(column: string) {
      switch (column) {
        case "title":
          return title;
        case "priority":
        case "status":
          return (
            <TableTaskChoice
              task={task}
              field={column}
              editable={editable}
              disabled={disabled || locked}
              canWrite={props.writeAccess.canWrite}
              change={props.changeTask}
            />
          );
        case "due":
          return <small className="table-due">{formatDate(task.end ?? "")}</small>;
        default: {
          const slot = fieldPositions.get(column);
          return row && slot ? (
            <ViewFieldValue field={slot.field} value={row[slot.index]} />
          ) : (
            <span className="view-field-value" data-unset />
          );
        }
      }
    }

    return (
      <div
        className="dashboard-row"
        data-task-row={task.id}
        data-view-task={watch ? task.id : undefined}
        ref={watch}
        data-selected={check?.checked ? "" : undefined}
        data-moving={moving && preview?.item.task.id === task.id}
        data-before={target?.before === task.id}
        data-after={Boolean(target && !target.before && index === tasks.length - 1)}
      >
        {renderCells(columns, unloaded, Boolean(row), cell)}
        {inline.session?.task.id === task.id && <InlineFieldEditor editor={inline} />}
      </div>
    );
  }

  /** A task with several assignees has a row in the group of each. */
  function renderRow(task: TaskDto, index: number, group?: number) {
    const row = group === undefined ? task.id : `${group}-${task.id}`;
    const showSubtasks = readable && expanded === row;
    const subtaskId = `table-subtasks-${row}`;
    const disclosure = (
      <button
        className="icon-button table-subtask-toggle"
        type="button"
        aria-label={`${showSubtasks ? "Collapse" : "Expand"} subtasks for ${task.title}`}
        aria-expanded={showSubtasks}
        aria-controls={showSubtasks ? subtaskId : undefined}
        onClick={() => setExpanded(showSubtasks ? undefined : row)}
      >
        <ChevronDown size={15} aria-hidden />
      </button>
    );
    return (
      <Fragment key={task.id}>
        {renderTask(task, index, readable && disclosure)}
        {showSubtasks && <TableSubtasks id={subtaskId} parent={task} props={props} />}
      </Fragment>
    );
  }

  function cancelMove() {
    cancelDrag();
    setMenu(undefined);
  }

  const creation = {
    addTask: props.addTask,
    editable,
    disabled: disabled || locked || Boolean(props.writeAccess.availability),
  };
  return (
    <>
      {notice}
      <TableTools tasks={tasks} selection={selection} cancelMove={cancelMove} />
      <InDisplay>
        <label>
          Group Rows By
          <select
            value={groupBy ?? ""}
            disabled={selecting || locked}
            onChange={(event) => {
              cancelMove();
              updateGroup(event.target.value);
            }}
          >
            <option value="">None</option>
            <option value="status">Status</option>
            <option value="priority">Priority</option>
            {(props.names.size > 1 || groupBy === "assignee") && (
              <option value="assignee">Assignee</option>
            )}
          </select>
        </label>
        {widths.toggle}
      </InDisplay>
      {widths.actions}
      <section
        className="dashboard-tasks project-table"
        data-movable={movable}
        data-selecting={selecting}
        data-defer-offscreen={!movable && tasks.length >= largeTableRows ? "" : undefined}
        data-resizing={widths.editing}
        style={
          {
            "--table-columns": tracks.map((width) => `${width}px`).join(" "),
            "--table-track-width": `${tracks.reduce((total, width) => total + width, 0)}px`,
            "--table-gaps": tracks.length - 1,
          } as CSSProperties
        }
        tabIndex={widths.focusable ? 0 : undefined}
        aria-label="Task Table"
        ref={table}
      >
        <div className="dashboard-row dashboard-labels">{columns.map(widths.heading)}</div>
        {groupBy ? (
          <TaskGroups
            key={groupBy}
            tasks={tasks}
            field={groupBy}
            names={props.names}
            selecting={selecting}
            editing={inline.session?.task.id}
            creation={creation}
            summary={props.summary}
            renderRow={renderRow}
          />
        ) : (
          tasks.map((task, index) => renderRow(task, index))
        )}
        {props.summary && (
          <TableSum summary={props.summary} stats={props.summary.overall} overall />
        )}
      </section>
      <EmptyTable count={tasks.length} filtered={filtered} />
      <TableTaskFooter {...creation} />
      {moving && preview && (
        <div
          className="drag-preview row-preview"
          aria-hidden="true"
          style={{ left: preview.point.x, top: preview.point.y }}
        >
          {preview.item.task.title}
        </div>
      )}
    </>
  );
}

function EmptyTable({ count, filtered }: { count: number; filtered: boolean }) {
  if (count) return null;
  return <p className="empty">{filtered ? "No tasks match this filter." : "No tasks yet"}</p>;
}

type TaskCreation = { addTask: Props["addTask"]; editable: boolean; disabled: boolean };

function TableTaskFooter({ addTask, editable, disabled }: TaskCreation) {
  if (!editable) return null;
  return (
    <div className="table-add-task">
      <button type="button" className="control" disabled={disabled} onClick={() => addTask()}>
        <Plus size={16} aria-hidden />
        Add Task
      </button>
    </div>
  );
}

function TableSubtasks({ id, parent, props }: { id: string; parent: TaskDto; props: Props }) {
  const { owner, expire, writeAccess, readable, disabled, edit } = props;
  const online = !writeAccess.availability;
  const { rows, retry } = useSubtaskRows({ parent, online, open: true, expire, owner });
  return (
    <div className="table-subtasks" id={id}>
      <SubtaskRows
        rows={rows}
        retry={retry}
        online={online}
        disabled={!readable || disabled}
        edit={(task) => {
          if (writeAccess.canWrite()) edit({ initial: task });
        }}
      />
    </div>
  );
}

export function useTableGrouping(saved: ViewDto["tableGrouping"] = "none") {
  const [search, setSearch] = useSearchParams();
  const group = (value: string | null): RowGrouping | undefined =>
    value === "status" || value === "priority" || value === "assignee" ? value : undefined;

  function updateGroup(value: string) {
    const next = new URLSearchParams(search);
    const choice = group(value);
    const selected = choice ?? "none";
    if (selected === saved) next.delete("group");
    else next.set("group", selected);
    setSearch(next, { preventScrollReset: true });
  }

  const choice = search.get("group");
  return { groupBy: choice === "none" ? undefined : (group(choice) ?? group(saved)), updateGroup };
}

function TaskGroups({
  tasks,
  field,
  names,
  selecting,
  editing,
  creation,
  summary,
  renderRow,
}: {
  tasks: TaskDto[];
  field: RowGrouping;
  names: MemberNames;
  selecting: boolean;
  editing?: string;
  creation: TaskCreation;
  summary?: TableSummary;
  renderRow: (task: TaskDto, index: number, group: number) => ReactNode;
}) {
  const [collapsed, setCollapsed] = useState<string[]>([]);
  return groupTasks(tasks, field, names).map(({ title, items, key }, group) => {
    const stats = summary?.groups.get(key);
    const expanded =
      selecting || !collapsed.includes(title) || items.some((task) => task.id === editing);
    return (
      <Fragment key={title}>
        <div className="saved-table-group">
          <button
            type="button"
            className="saved-table-group-toggle"
            aria-expanded={expanded}
            disabled={selecting || editing !== undefined}
            onClick={() =>
              setCollapsed((before) =>
                expanded ? [...before, title] : before.filter((item) => item !== title)
              )
            }
          >
            <ChevronDown size={16} aria-hidden />
            <span>{title}</span>
            <span>
              {items.length} {items.length === 1 ? "task" : "tasks"}
            </span>
          </button>
          {creation.editable && field !== "assignee" && (
            <button
              type="button"
              className="control"
              aria-label={`Add Task to ${title}`}
              disabled={creation.disabled}
              onClick={() => {
                setCollapsed((before) => before.filter((item) => item !== title));
                const first = items[0];
                creation.addTask(
                  field === "status" ? { status: first.status } : { priority: first.priority }
                );
              }}
            >
              <Plus size={16} aria-hidden />
              Add Task
            </button>
          )}
        </div>
        {summary && stats && <TableSum summary={summary} stats={stats} />}
        {expanded && items.map((task, index) => renderRow(task, index, group))}
      </Fragment>
    );
  });
}

function TableSum({
  summary,
  stats,
  overall,
}: {
  summary: TableSummary;
  stats: NumberStatsDto;
  overall?: boolean;
}) {
  const value = stats.valueCount ? formatSummaryNumber(stats.sum) : "No values";
  return (
    <div className="table-sum" data-overall={overall || undefined}>
      <span>{overall ? `Total ${summary.title}` : `${summary.title} Sum`}</span>
      <strong>
        {value}
        {stats.valueCount > 0 && summary.unit && ` ${summary.unit}`}
      </strong>
    </div>
  );
}

function TableTools({
  tasks,
  selection,
  cancelMove,
}: {
  tasks: TaskDto[];
  selection: ReturnType<typeof useTaskSelection>;
  cancelMove: () => void;
}) {
  const selecting = selection.active;
  return (
    <div className="table-tools" data-selecting={selecting}>
      <div className="section-heading">
        <h2>Tasks</h2>
        <Progress
          done={tasks.filter((item) => item.status === "done").length}
          total={tasks.length}
        />
        {selection.visible && (
          <button
            type="button"
            className="control"
            ref={selection.button}
            aria-expanded={selecting}
            aria-disabled={selection.toggleDisabled}
            onClick={() => selection.toggle(cancelMove)}
          >
            {selecting ? "Cancel Selection" : "Select Tasks"}
          </button>
        )}
      </div>
      {selecting && (
        <TaskBulkEditor
          key={selection.count === 0 ? "empty" : "selected"}
          count={selection.count}
          disabled={selection.editorDisabled}
          saving={selection.saving}
          apply={selection.apply}
        />
      )}
      {selection.issue && (
        <div className="table-bulk" role="alert">
          <span>{selection.issue}</span>
          <button
            type="button"
            className="control"
            disabled={selection.refreshDisabled}
            onClick={selection.recover}
          >
            Refresh Table
          </button>
        </div>
      )}
    </div>
  );
}

function RowMoves({
  index,
  total,
  step,
}: {
  index: number;
  total: number;
  step: (index: number, direction: -1 | 1) => Promise<void>;
}) {
  return (
    <div className="row-moves">
      {index > 0 && (
        <button className="control" type="button" onClick={() => step(index, -1)}>
          Move Up
        </button>
      )}
      {index < total - 1 && (
        <button className="control" type="button" onClick={() => step(index, 1)}>
          Move Down
        </button>
      )}
    </div>
  );
}
