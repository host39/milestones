import {
  InlineFieldButton,
  InlineFieldEditor,
  type InlineFields,
} from "@web/planning/inline-fields";
import { taskStatus } from "@web/planning/lists";
import { type BulkAccess, TaskBulkEditor, useTaskSelection } from "@web/planning/task-bulk-editor";
import { type MoveSource, type OrderProps, useTaskOrder } from "@web/planning/task-order";
import { Progress, StatusPill } from "@web/workspace/controls";
import { formatDate } from "@web/workspace/model";
import { type DragPosition, usePointerDrag } from "@web/workspace/pointer-drag";
import { GripVertical } from "lucide-react";
import { useRef, useState } from "react";

type Target = { before?: string };
type Preview = { item: MoveSource; point: DragPosition; target?: Target };
const largeTableRows = 100;
type Props = Omit<OrderProps, "refresh"> & BulkAccess & { inline: InlineFields };

function targetAt(
  table: HTMLElement | null,
  item: MoveSource,
  { x, y }: DragPosition
): Target | undefined {
  const row = document.elementFromPoint(x, y)?.closest<HTMLElement>("[data-task-row]");
  if (!row || !table?.contains(row) || row.dataset.taskRow === item.task.id) return;
  const box = row.getBoundingClientRect();
  const before =
    y < box.top + box.height / 2
      ? row.dataset.taskRow
      : (row.nextElementSibling?.getAttribute("data-task-row") ?? undefined);
  if (before !== item.task.id) return { before };
}

export function ProjectTable(props: Props) {
  const { tasks, view, edit, disabled, archived, filtered, inline } = props;
  const { busy, move, notice } = useTaskOrder(props);
  const table = useRef<HTMLDivElement>(null);
  const [preview, setPreview] = useState<Preview>();
  const [menu, setMenu] = useState<string>();
  const selection = useTaskSelection(props, Boolean(preview ?? inline.session ?? busy));
  const selecting = selection.active;
  const editable = !archived && !selecting;
  const movable = editable && !filtered && view.sort.length === 0 && tasks.length > 1;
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

  if (!tasks.length && !selecting) return <p className="empty">No tasks yet</p>;
  return (
    <>
      {notice}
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
              onClick={() =>
                selection.toggle(() => {
                  cancelDrag();
                  setMenu(undefined);
                })
              }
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
      <div
        className="dashboard-tasks project-table"
        data-movable={movable}
        data-selecting={selecting}
        data-defer-offscreen={!movable && tasks.length >= largeTableRows ? "" : undefined}
        ref={table}
      >
        <div className="dashboard-row dashboard-labels">
          <span>Task</span>
          <span>Priority</span>
          <span>Status</span>
          <span>Due</span>
        </div>
        {tasks.map((task, index) => {
          const check = selection.check(task);
          return (
            <div
              className="dashboard-row"
              key={task.id}
              data-task-row={task.id}
              data-selected={check?.checked ? "" : undefined}
              data-moving={moving && preview?.item.task.id === task.id}
              data-before={target?.before === task.id}
              data-after={Boolean(target && !target.before && index === tasks.length - 1)}
            >
              <div className="task-cell">
                {check && (
                  <label className="task-check">
                    <input type="checkbox" aria-label={`Select ${task.title}`} {...check} />
                  </label>
                )}
                {movable && (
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
                )}
                {!editable ? (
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
                {moving && menu === task.id && (
                  <div className="row-moves">
                    {index > 0 && (
                      <button className="control" type="button" onClick={() => step(index, -1)}>
                        Move Up
                      </button>
                    )}
                    {index < tasks.length - 1 && (
                      <button className="control" type="button" onClick={() => step(index, 1)}>
                        Move Down
                      </button>
                    )}
                  </div>
                )}
                <InlineFieldButton task={task} editor={inline} disabled={busy} hidden={!editable} />
              </div>
              <small className="capitalize">{task.priority}</small>
              <StatusPill status={taskStatus[task.status]} />
              <small>{formatDate(task.end ?? "")}</small>
              {inline.session?.task.id === task.id && <InlineFieldEditor editor={inline} />}
            </div>
          );
        })}
      </div>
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
