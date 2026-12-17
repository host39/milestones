import type { ListResponse, ProjectDto, TaskDto } from "@milestones/contracts";
import { listOpenTasks, OwnerMismatch } from "@web/api/planning";
import { unauthorized } from "@web/planning/data";
import { taskStatus } from "@web/planning/lists";
import type { TaskEdit } from "@web/planning/task-editor";
import { planningProjectUrl } from "@web/planning/view-path";
import { StatusPill } from "@web/workspace/controls";
import { formatDate } from "@web/workspace/model";
import { ChevronLeft, ChevronRight } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { Link } from "react-router-dom";

const limit = 8;
type Props = {
  owner: string;
  projects: ProjectDto[];
  disabled: boolean;
  expire: () => void;
  edit: (draft: TaskEdit) => void;
};

type Result = {
  projects: ProjectDto[];
  query: { offset: number; limit: number };
  page?: ListResponse<TaskDto>;
};

export function OpenTasks({ owner, projects, disabled, expire, edit }: Props) {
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
  function rows() {
    if (!active.size || page?.total === 0) return <p className="empty">No open tasks</p>;
    if (!current)
      return <p role="status">{disabled ? "Open tasks unavailable" : "Loading open tasks…"}</p>;
    if (!page)
      return (
        <div className="empty">
          Couldn’t load open tasks.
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
    return (
      <div className="dashboard-tasks">
        <div className="dashboard-row dashboard-labels">
          <span>Task</span>
          <span>Project</span>
          <span>Status</span>
          <span>Due</span>
        </div>
        {page.items.map((task) => (
          <div className="dashboard-row" key={task.id}>
            <span className="task-cell">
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
              to={planningProjectUrl(task.projectId)}
            >
              {active.get(task.projectId)}
            </Link>
            <StatusPill status={taskStatus[task.status]} />
            <small>{formatDate(task.end ?? "")}</small>
          </div>
        ))}
      </div>
    );
  }
  return (
    <section className="home-tasks" aria-labelledby="open-tasks">
      <header className="section-heading">
        <h2 id="open-tasks">Open Tasks</h2>
        {available?.page && available.page.total > limit && (
          <div className="header-actions">
            <small aria-live="polite">
              Page {offset / limit + 1} of {Math.ceil(available.page.total / limit)}
            </small>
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
              disabled={disabled || offset + limit >= available.page.total}
              onClick={() => setQuery({ limit, offset: offset + limit })}
            >
              <ChevronRight size={16} />
            </button>
          </div>
        )}
      </header>
      {rows()}
    </section>
  );
}
