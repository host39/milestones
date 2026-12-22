import type { ListResponse, ProjectDto, TaskDto } from "@milestones/contracts";
import { listOpenTasks, OwnerMismatch } from "@web/api/planning";
import { unauthorized } from "@web/planning/data";
import type { HomeSettings } from "@web/planning/home-settings";
import { taskStatus } from "@web/planning/lists";
import type { TaskEdit } from "@web/planning/task-editor";
import { planningProjectUrl } from "@web/planning/view-path";
import { StatusPill } from "@web/workspace/controls";
import { RangeSelect, within } from "@web/workspace/home";
import { formatDate, ranges, today } from "@web/workspace/model";
import { ChevronLeft, ChevronRight } from "lucide-react";
import { type CSSProperties, useEffect, useMemo, useState } from "react";
import { Link } from "react-router-dom";

const limit = 20;
type Props = {
  owner: string;
  projects: ProjectDto[];
  colors: ReadonlyMap<string, string | undefined>;
  range: HomeSettings["due"];
  setRange: (range: HomeSettings["due"]) => void;
  disabled: boolean;
  expire: () => void;
  edit: (draft: TaskEdit) => void;
  finish: (task: TaskDto) => void;
};

type Result = {
  projects: ProjectDto[];
  query: { offset: number; limit: number };
  page?: ListResponse<TaskDto>;
};

function groupByDue(tasks: TaskDto[], range: Props["range"]) {
  const overdue = tasks.filter(({ end }) => end && end < today);
  const dated = tasks.filter(({ end }) => end && end >= today && within(end, range));
  const undated = range === "All Dates" ? tasks.filter(({ end }) => !end) : [];
  return [
    { label: "Overdue", tasks: overdue },
    { label: range === "All Dates" ? "Upcoming" : range, tasks: dated },
    { label: "No Date", tasks: undated },
  ].filter((group) => group.tasks.length > 0);
}

export function OpenTasks({
  owner,
  projects,
  colors,
  range,
  setRange,
  disabled,
  expire,
  edit,
  finish,
}: Props) {
  const active = useMemo(
    () => new Map(projects.filter((item) => !item.archived).map((item) => [item.id, item.title])),
    [projects]
  );
  const [query, setQuery] = useState({ limit, offset: 0 });
  const [result, setResult] = useState<Result>();
  const { offset } = query;

  // A directory refresh also invalidates this page, including after edits and stream updates.
  useEffect(() => {
    if (disabled || !active.size) return;
    const request = new AbortController();
    void listOpenTasks(owner, query, request.signal).then(
      (page) => {
        if (request.signal.aborted) return;
        const last = Math.max(0, Math.ceil(page.total / limit) - 1) * limit;
        if (offset > last) return setQuery({ limit, offset: last });
        const valid = page.items.every((task) => active.has(task.projectId));
        setResult({ projects, query, page: valid ? page : undefined });
      },
      (error: unknown) => {
        if (request.signal.aborted) return;
        if (unauthorized(error) || error instanceof OwnerMismatch) return expire();
        setResult({ projects, query });
      }
    );
    return () => request.abort();
  }, [active, disabled, expire, offset, owner, projects, query]);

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
    const groups = groupByDue(page?.items ?? [], range);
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

function TaskRow({
  task,
  project,
  color,
  disabled,
  edit,
  finish,
}: Pick<Props, "disabled" | "edit" | "finish"> & {
  task: TaskDto;
  project?: string;
  color?: string;
}) {
  return (
    <div className="dashboard-row">
      <span className="task-cell">
        <input
          type="checkbox"
          aria-label={`Mark ${task.title} done`}
          checked={false}
          disabled={disabled}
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
