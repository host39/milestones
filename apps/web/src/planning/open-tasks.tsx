import type { ListResponse, ProjectDto, TaskDto } from "@milestones/contracts";
import type { HomeSettings } from "@web/planning/home-settings";
import { taskStatus } from "@web/planning/lists";
import { planningProjectUrl } from "@web/planning/view-path";
import { StatusPill } from "@web/workspace/controls";
import { RangeSelect, within } from "@web/workspace/home";
import { formatDate, ranges, today } from "@web/workspace/model";
import { ChevronLeft, ChevronRight } from "lucide-react";
import { type CSSProperties, useEffect, useMemo, useState } from "react";
import { Link } from "react-router-dom";

const limit = 20;
export type OpenTask = Pick<TaskDto, "id" | "projectId" | "title" | "status" | "end"> &
  Partial<Pick<TaskDto, "assignees">>;
type Projects = Pick<ProjectDto, "id" | "title" | "archived">[];
export type OpenTaskAccess<Task extends OpenTask> = {
  /** Keep this stable: a new function reads the page again. */
  load: (
    page: { offset: number; limit: number; assigned: boolean },
    signal: AbortSignal
  ) => Promise<ListResponse<Task>>;
  /** Handles a session that ended, and says whether it did. */
  ended: (error: unknown) => boolean;
  disabled: boolean;
  /** Whether this account only views the project. */
  readOnly?: (project: string) => boolean;
  edit: (draft: { initial: Task }) => void;
  finish: (task: Task) => void;
};
type Props<Task extends OpenTask> = OpenTaskAccess<Task> & {
  projects: Projects;
  colors: ReadonlyMap<string, string | undefined>;
  range: HomeSettings["due"];
  setRange: (range: HomeSettings["due"]) => void;
  assigned: boolean;
  setAssigned: (assigned: boolean) => void;
  /** Whether others share something with this account. */
  shared: boolean;
};

type Result<Task> = {
  projects: Projects;
  query: { offset: number; limit: number };
  page?: ListResponse<Task>;
};

function groupByDue<Task extends OpenTask>(tasks: Task[], range: HomeSettings["due"]) {
  const overdue = tasks.filter(({ end }) => end && end < today);
  const dated = tasks.filter(({ end }) => end && end >= today && within(end, range));
  const undated = range === "All Dates" ? tasks.filter(({ end }) => !end) : [];
  return [
    { label: "Overdue", tasks: overdue },
    { label: range === "All Dates" ? "Upcoming" : range, tasks: dated },
    { label: "No Date", tasks: undated },
  ].filter((group) => group.tasks.length > 0);
}

export function OpenTasks<Task extends OpenTask>({
  load,
  ended,
  projects,
  colors,
  range,
  setRange,
  assigned,
  setAssigned,
  shared,
  disabled,
  readOnly,
  edit,
  finish,
}: Props<Task>) {
  const active = useMemo(
    () => new Map(projects.filter((item) => !item.archived).map((item) => [item.id, item.title])),
    [projects]
  );
  const [query, setQuery] = useState({ limit, offset: 0 });
  const [result, setResult] = useState<Result<Task>>();
  const { offset } = query;

  // A directory refresh also invalidates this page, including after edits and stream updates.
  useEffect(() => {
    if (disabled || !active.size) return;
    const request = new AbortController();
    void load({ ...query, assigned }, request.signal).then(
      (page) => {
        if (request.signal.aborted) return;
        const last = Math.max(0, Math.ceil(page.total / limit) - 1) * limit;
        if (offset > last) return setQuery({ limit, offset: last });
        setResult({ projects, query, page });
      },
      (error: unknown) => {
        if (request.signal.aborted || ended(error)) return;
        setResult({ projects, query });
      }
    );
    return () => request.abort();
  }, [active, assigned, disabled, ended, load, offset, projects, query]);

  const available = result?.projects === projects ? result : undefined;
  const current = available?.query === query ? available : undefined;
  const page = current?.page;
  // The server sorts by due date, so a last row inside the range means the next page may continue it.
  const last = available?.page?.items.at(-1);
  const more =
    available?.page !== undefined &&
    offset + limit < available.page.total &&
    last !== undefined &&
    within(last.end ?? "", range);

  const withPeople =
    shared || assigned || available?.page?.items.some((task) => task.assignees?.length);

  function rows() {
    if (active.size && !current)
      return <p role="status">{disabled ? "Tasks unavailable" : "Loading tasks…"}</p>;
    if (active.size && !page)
      return (
        <div className="empty">
          Couldn’t load tasks.
          <button
            type="button"
            className="control"
            disabled={disabled}
            onClick={() => setQuery({ ...query })}
          >
            Retry
          </button>
        </div>
      );
    const groups = groupByDue(
      // The Android app does not list the projects others share.
      page?.items.filter((task) => active.has(task.projectId)) ?? [],
      range
    );
    if (!groups.length)
      return (
        <p className="empty">
          {range === "All Dates" ? "No open tasks" : "No tasks due in this range"}
        </p>
      );
    return (
      <div className="dashboard-tasks">
        <div className="dashboard-row dashboard-labels">
          <span>Task</span>
          <span>Project</span>
          <span>Status</span>
          <span>Due</span>
        </div>
        {groups.map((group) => (
          <section key={group.label} aria-label={group.label}>
            <h3>
              {group.label} <span className="count">{group.tasks.length}</span>
            </h3>
            {group.tasks.map((task) => (
              <TaskRow
                key={task.id}
                task={task}
                project={active.get(task.projectId)}
                color={colors.get(task.projectId)}
                disabled={disabled}
                locked={disabled || Boolean(readOnly?.(task.projectId))}
                edit={edit}
                finish={finish}
              />
            ))}
          </section>
        ))}
      </div>
    );
  }
  return (
    <section className="home-tasks" aria-labelledby="open-tasks">
      <header className="section-heading">
        <h2 id="open-tasks">Tasks Due</h2>
        <div className="header-actions">
          {(offset > 0 || more) && (
            <>
              <button
                type="button"
                className="icon-button"
                aria-label="Previous tasks"
                disabled={disabled || offset === 0}
                onClick={() => setQuery({ limit, offset: offset - limit })}
              >
                <ChevronLeft size={16} />
              </button>
              <button
                type="button"
                className="icon-button"
                aria-label="Next tasks"
                disabled={disabled || !more}
                onClick={() => setQuery({ limit, offset: offset + limit })}
              >
                <ChevronRight size={16} />
              </button>
            </>
          )}
          {withPeople && (
            <label className="checkbox-label">
              <input
                type="checkbox"
                checked={assigned}
                onChange={(event) => {
                  setQuery({ limit, offset: 0 });
                  setAssigned(event.currentTarget.checked);
                }}
              />
              Assigned to Me
            </label>
          )}
          <RangeSelect
            label="Tasks Due range"
            value={range}
            options={ranges}
            change={(value) => {
              setQuery({ limit, offset: 0 });
              setRange(value);
            }}
          />
        </div>
      </header>
      {rows()}
    </section>
  );
}

function TaskRow<Task extends OpenTask>({
  task,
  project,
  color,
  disabled,
  locked,
  edit,
  finish,
}: Pick<Props<Task>, "disabled" | "edit" | "finish"> & {
  task: Task;
  project?: string;
  color?: string;
  locked: boolean;
}) {
  return (
    <div className="dashboard-row">
      <span className="task-cell">
        <input
          type="checkbox"
          aria-label={`Mark ${task.title} done`}
          checked={false}
          disabled={locked}
          onChange={() => finish(task)}
        />
        <button
          type="button"
          className="task-name"
          disabled={disabled}
          onClick={() => edit({ initial: task })}
        >
          {task.title}
        </button>
      </span>
      <Link
        className="project-mark comparison-project"
        style={{ "--project-color": color } as CSSProperties}
        to={planningProjectUrl(task.projectId)}
      >
        {project}
      </Link>
      <StatusPill status={taskStatus[task.status]} />
      <small className={task.end && task.end < today ? "risk" : undefined}>
        {formatDate(task.end ?? "")}
      </small>
    </div>
  );
}
