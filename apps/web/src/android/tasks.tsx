import {
  type Account,
  code,
  type Editable,
  type EditTarget,
  editDetails,
  needsSession,
  type PlannedTask,
  pageSize,
  type SavedTable,
  type Task,
} from "@web/android/api";
import { type ProjectItem, taskPriority, taskStatus } from "@web/planning/lists";
import { planningProjectUrl } from "@web/planning/view-path";
import { StatusPill } from "@web/workspace/controls";
import { formatDate, today } from "@web/workspace/model";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { Link } from "react-router-dom";

export type TaskTarget = Extract<EditTarget, { kind: "Task" }>;
type CardTask = Pick<Task, "id" | "title" | "status" | "end"> &
  Partial<Pick<SavedTable["items"][number], "start" | "priority" | "estimate" | "trackedMinutes">>;
export type SetTaskStatus = (target: TaskTarget, status: Task["status"]) => void;

/** Changes a status straight from a list. The page waits to reload until the server answers. */
export function useTaskStatus(
  account: Account,
  recheck: () => void,
  saved: (target: TaskTarget, result: Editable | string) => void
) {
  const pending = useRef(false);
  const [saving, setSaving] = useState(false);
  useLayoutEffect(
    () => () => {
      pending.current = false;
    },
    []
  );

  function failed(target: TaskTarget, error: unknown) {
    if (!pending.current) return;
    if (needsSession(error)) return recheck();
    saved(
      target,
      ["CONFLICT", "MISSING"].includes(code(error) ?? "")
        ? "The task changed. Check it before trying again."
        : "Couldn’t confirm the change. Check the task before trying again."
    );
  }

  async function change(target: TaskTarget, status: Task["status"]) {
    if (pending.current || !navigator.onLine || document.hidden) return;
    pending.current = true;
    setSaving(true);
    try {
      const latest = await editDetails(account, target, undefined, { status });
      if (pending.current) saved(target, latest);
    } catch (error) {
      failed(target, error);
    } finally {
      pending.current = false;
      setSaving(false);
    }
  }

  return { saving, setStatus: (...args: Parameters<SetTaskStatus>) => void change(...args) };
}

/** The selected tab already shows the name, so only screen readers land on it. */
export function ViewTitle({ title }: { title: string }) {
  const heading = useRef<HTMLHeadingElement>(null);
  useEffect(() => heading.current?.focus(), []);
  return (
    <h2 ref={heading} tabIndex={-1} className="sr-only">
      {title}
    </h2>
  );
}

function dueText(end: string, late: boolean) {
  const date = formatDate(end);
  return late ? `Overdue, ${date}` : date;
}

export function TaskFacts({ task }: { task: CardTask }) {
  const { status, start, end, priority, estimate, trackedMinutes } = task;
  const late = Boolean(end && end < today && status !== "done");
  const facts = [
    start && `Starts ${formatDate(start)}`,
    priority && taskPriority[priority],
    typeof estimate === "number" && `${estimate} ${estimate === 1 ? "pt" : "pts"}`,
    typeof trackedMinutes === "number" && `${trackedMinutes} min`,
  ].filter(Boolean);
  if (!end && !facts.length) return null;
  return (
    <small>
      {end && <span className={late ? "late" : undefined}>{dueText(end, late)}</span>}
      {end && facts.length > 0 && " · "}
      {facts.join(" · ")}
    </small>
  );
}

export function TaskCard({
  target,
  task,
  busy,
  edit,
  setStatus,
}: {
  target: TaskTarget;
  task: CardTask;
  busy: boolean;
  edit: (target: TaskTarget) => void;
  setStatus: SetTaskStatus;
}) {
  const done = task.status === "done";
  return (
    <article className="task-card task-line">
      <input
        type="checkbox"
        aria-label={`Mark ${task.title} ${done ? "not done" : "done"}`}
        checked={done}
        disabled={busy}
        onChange={() => setStatus(target, done ? "todo" : "done")}
      />
      <div>
        <h3>
          <button
            type="button"
            className="task-name"
            disabled={busy}
            aria-label={`Edit Task Details for ${task.title}`}
            onClick={() => edit(target)}
          >
            {task.title}
          </button>
        </h3>
        <div className="card-meta">
          <StatusPill status={taskStatus[task.status]} />
          <TaskFacts task={task} />
        </div>
      </div>
    </article>
  );
}

type ListProps = {
  busy: boolean;
  edit: (target: TaskTarget) => void;
  setStatus: SetTaskStatus;
};

const order = ["inProgress", "todo", "done"] as const;

export function TaskGroups({
  project,
  items,
  total,
  ...props
}: ListProps & { project: string; items: Task[]; total: number }) {
  return order.map((status) => {
    const group = items.filter((task) => task.status === status);
    if (!group.length) return null;
    return (
      <section key={status} aria-label={taskStatus[status]}>
        <h2 className="group-title">
          {taskStatus[status]} {total <= pageSize && <span className="count">{group.length}</span>}
        </h2>
        <div className="task-list">
          {group.map((task) => (
            <TaskCard
              key={task.id}
              {...props}
              target={{ kind: "Task", project, initial: task }}
              task={task}
            />
          ))}
        </div>
      </section>
    );
  });
}

/** Tasks of several projects. The app cannot change subtasks, so those are read only. */
export function PlannedTasks({
  items,
  projects,
  ...props
}: ListProps & { items: PlannedTask[]; projects: ProjectItem[] }) {
  const groups = new Map<string, PlannedTask[]>();
  for (const task of items) {
    const group = groups.get(task.projectId);
    if (group) group.push(task);
    else groups.set(task.projectId, [task]);
  }
  return [...groups].map(([id, group]) => (
    <section key={id} aria-labelledby={`project-${id}`}>
      <h2 className="group-title" id={`project-${id}`}>
        <Link to={planningProjectUrl(id)}>
          {projects.find((project) => project.id === id)?.title ?? "Project"}
        </Link>
      </h2>
      <div className="task-list">
        {group.map((task) =>
          task.parentTaskId === null ? (
            <TaskCard
              key={task.id}
              {...props}
              target={{ kind: "Task", project: id, initial: task }}
              task={task}
            />
          ) : (
            <article key={task.id} className="task-card subtask-card">
              <h3>{task.title}</h3>
              <div className="card-meta">
                <StatusPill status={taskStatus[task.status]} />
                <TaskFacts task={task} />
              </div>
            </article>
          )
        )}
      </div>
    </section>
  ));
}

export function Pagination({
  total,
  offset,
  busy,
  go,
}: {
  total: number;
  offset: number;
  busy: boolean;
  go: (offset: number) => void;
}) {
  if (total <= pageSize) return null;
  return (
    <nav className="section-heading" aria-label="Pages">
      <button
        type="button"
        className="control"
        disabled={!offset || busy}
        onClick={() => go(offset - pageSize)}
      >
        Previous
      </button>
      <span>
        Page {offset / pageSize + 1} of {Math.ceil(total / pageSize)}
      </span>
      <button
        type="button"
        className="control"
        disabled={offset + pageSize >= total || busy}
        onClick={() => go(offset + pageSize)}
      >
        Next
      </button>
    </nav>
  );
}
