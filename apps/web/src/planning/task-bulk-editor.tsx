import { type TaskDto, taskBatchLimit, taskSchema } from "@milestones/contracts";
import { ApiError } from "@web/api/errors";
import type { PlanningWriteAccess } from "@web/planning/connection";
import type { usePlanning } from "@web/planning/data";
import { taskPriority, taskStatus } from "@web/planning/lists";
import type { OrderProps } from "@web/planning/task-order";
import { useRef, useState } from "react";

type TaskChanges = Partial<Pick<TaskDto, "priority" | "status">>;
const staleSelection = "The selected tasks changed or are unavailable. Refresh Table to review.";

export type BulkAccess = {
  changeTasks: ReturnType<typeof usePlanning>["changeTasks"];
  refresh: ReturnType<typeof usePlanning>["refresh"];
  writeAccess: PlanningWriteAccess;
};

function bulkError(error: unknown) {
  if (error instanceof ApiError) {
    if ([404, 409, 412].includes(error.status)) return staleSelection;
    if (error.status === 400 || error.status === 422)
      return "The server rejected these changes. Refresh Table before selecting tasks again.";
  }
  return "Couldn’t confirm the update. Refresh Table to check the current tasks.";
}

export function useTaskSelection(
  {
    tasks,
    view,
    archived,
    changeTasks,
    refresh,
    writeAccess,
  }: BulkAccess & Pick<OrderProps, "tasks" | "view" | "archived">,
  blocked: boolean
) {
  const button = useRef<HTMLButtonElement>(null);
  const running = useRef(false);
  // Keep the original revisions until the user explicitly selects fresh rows.
  const [rows, setRows] = useState<Map<string, TaskDto>>();
  const [failure, setFailure] = useState<string>();
  const [operation, setOperation] = useState<"saving" | "refreshing">();
  const active = rows !== undefined && !archived;
  const count = rows?.size ?? 0;
  const eligible = (task: TaskDto) =>
    task.projectId === view.projectId && task.parentTaskId === null;
  const stale =
    active &&
    count > 0 &&
    tasks.filter((task) => eligible(task) && rows.get(task.id)?.revision === task.revision)
      .length !== count;
  const issue = failure ?? (stale ? staleSelection : undefined);
  const locked = blocked || Boolean(operation || writeAccess.availability);

  function close() {
    setRows(undefined);
    requestAnimationFrame(() => {
      if (document.activeElement === document.body) button.current?.focus();
    });
  }

  function toggle(resetDrag: () => void) {
    if (running.current || failure) return;
    if (active) return close();
    if (locked || archived || !writeAccess.canWrite()) return;
    resetDrag();
    setRows(new Map());
  }

  function toggleTask(task: TaskDto) {
    if (!active || locked || issue || !writeAccess.canWrite()) return;
    setRows((current) => {
      if (!current) return;
      const next = new Map(current);
      if (!next.delete(task.id) && next.size < taskBatchLimit) next.set(task.id, task);
      return next;
    });
  }

  function check(task: TaskDto) {
    if (!active || !eligible(task)) return;
    const checked = rows.has(task.id);
    return {
      checked,
      disabled: locked || Boolean(issue) || (!checked && count >= taskBatchLimit),
      onChange: () => toggleTask(task),
    };
  }

  async function apply(changes: TaskChanges) {
    if (!rows?.size || !active || locked || issue || running.current || !writeAccess.canWrite())
      return;
    running.current = true;
    setOperation("saving");
    try {
      const result = await changeTasks(view, [...rows.values()], changes);
      if (result) setFailure(bulkError(result.error));
      else close();
    } finally {
      running.current = false;
      setOperation(undefined);
    }
  }

  async function recover() {
    if (running.current || writeAccess.availability) return;
    running.current = true;
    setOperation("refreshing");
    try {
      if (await refresh()) {
        setFailure(undefined);
        close();
      }
    } finally {
      running.current = false;
      setOperation(undefined);
    }
  }

  return {
    button,
    active,
    count,
    issue,
    check,
    toggle,
    apply,
    recover,
    visible: !archived && (active || tasks.some(eligible)),
    toggleDisabled: Boolean(operation || failure || (!active && locked)),
    editorDisabled: locked || Boolean(issue),
    refreshDisabled: Boolean(operation || writeAccess.availability),
    saving: operation === "saving",
  };
}

type Props = {
  count: number;
  disabled: boolean;
  saving: boolean;
  apply: (changes: TaskChanges) => void;
};

export function TaskBulkEditor({ count, disabled, saving, apply }: Props) {
  const [status, setStatus] = useState<TaskDto["status"]>();
  const [priority, setPriority] = useState<TaskDto["priority"]>();

  return (
    <form
      className="table-bulk"
      aria-label="Bulk Edit Tasks"
      onSubmit={(event) => {
        event.preventDefault();
        if (!disabled && count && (status || priority))
          apply({ ...(status && { status }), ...(priority && { priority }) });
      }}
    >
      <span role="status">
        {count} Selected{count === taskBatchLimit && ` (Maximum ${taskBatchLimit})`}
      </span>
      {count > 0 && (
        <>
          <label>
            Status
            <select
              value={status ?? ""}
              disabled={disabled}
              onChange={(event) => {
                const value = event.currentTarget.value;
                setStatus(value ? taskSchema.shape.status.parse(value) : undefined);
              }}
            >
              <option value="">Keep Current</option>
              {Object.entries(taskStatus).map(([value, label]) => (
                <option key={value} value={value}>
                  {label}
                </option>
              ))}
            </select>
          </label>
          <label>
            Priority
            <select
              value={priority ?? ""}
              disabled={disabled}
              onChange={(event) => {
                const value = event.currentTarget.value;
                setPriority(value ? taskSchema.shape.priority.parse(value) : undefined);
              }}
            >
              <option value="">Keep Current</option>
              {Object.entries(taskPriority).map(([value, label]) => (
                <option key={value} value={value}>
                  {label}
                </option>
              ))}
            </select>
          </label>
          <button type="submit" className="primary" disabled={disabled || (!status && !priority)}>
            {saving ? "Saving…" : "Apply Changes"}
          </button>
        </>
      )}
    </form>
  );
}
