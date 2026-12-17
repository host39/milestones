import {
  createViewRequestSchema,
  type GoalDto,
  goalSchema,
  type ProjectDto,
  projectSchema,
  type TaskDto,
  type ViewLayoutDto,
} from "@milestones/contracts";
import { type TaskSelection, taskSelectionLimit } from "@web/api/planning";
import { taskStatus } from "@web/planning/lists";
import { viewLayouts } from "@web/planning/view-layout";
import { planningProjectUrl } from "@web/planning/view-path";
import { Board } from "@web/workspace/board";
import { StatusPill } from "@web/workspace/controls";
import { formatDate } from "@web/workspace/model";
import { Roadmap } from "@web/workspace/roadmap";
import { ChevronDown } from "lucide-react";
import { useState } from "react";
import { Link, type SetURLSearchParams } from "react-router-dom";

export function readTaskSelection(goals: string | null, projects: string | null): TaskSelection {
  const ids = (query: string | null, valid: (id: string) => boolean) => [
    ...new Set((query ?? "").toLowerCase().split(",").filter(valid)),
  ];
  const goalIds = ids(goals, (id) => goalSchema.shape.id.safeParse(id).success).slice(
    0,
    taskSelectionLimit
  );
  const projectIds = ids(projects, (id) => projectSchema.shape.id.safeParse(id).success).slice(
    0,
    taskSelectionLimit - goalIds.length
  );
  return { goalIds, projectIds };
}

type Props = {
  goals: GoalDto[];
  projects: ProjectDto[];
  selection: TaskSelection;
  tasks?: TaskDto[];
  search: URLSearchParams;
  setSearch: SetURLSearchParams;
};

export function Comparison({ goals, projects, selection, tasks, search, setSearch }: Props) {
  const active = projects.filter((project) => !project.archived);
  const titles = new Map(goals.map((goal) => [goal.id, goal.title]));
  const count = selection.goalIds.length + selection.projectIds.length;
  const layout =
    createViewRequestSchema.shape.layout.safeParse(search.get("layout")).data ?? "table";

  function change(field: keyof TaskSelection, id: string, checked: boolean) {
    const ids = checked
      ? [...selection[field], id]
      : selection[field].filter((value) => value !== id);
    const next = new URLSearchParams(search);
    if (ids.length) next.set(field, ids.join(","));
    else next.delete(field);
    setSearch(next);
  }

  function clear() {
    const next = new URLSearchParams(search);
    next.delete("goalIds");
    next.delete("projectIds");
    setSearch(next);
  }

  function checkbox(field: keyof TaskSelection, item: { id: string; title: string }) {
    const checked = selection[field].includes(item.id);
    return (
      <label key={item.id}>
        <input
          type="checkbox"
          checked={checked}
          disabled={!checked && count >= taskSelectionLimit}
          onChange={(event) => change(field, item.id, event.target.checked)}
        />
        {item.title}
      </label>
    );
  }

  return (
    <section className="task-comparison" aria-label="Task comparison">
      <div className="comparison-scope">
        <fieldset>
          <legend>Goals</legend>
          {goals.map((goal) => checkbox("goalIds", goal))}
          {!goals.length && <small>No goals</small>}
        </fieldset>
        <fieldset>
          <legend>Projects</legend>
          {active.map((project) =>
            checkbox("projectIds", {
              id: project.id,
              title:
                project.goalId && titles.has(project.goalId)
                  ? `${project.title} · ${titles.get(project.goalId)}`
                  : project.title,
            })
          )}
          {!active.length && <small>No active projects</small>}
        </fieldset>
      </div>
      {count > 0 && (
        <button type="button" className="control" onClick={clear}>
          Clear selection
        </button>
      )}
      {count === taskSelectionLimit && (
        <p role="status">Selection limit reached ({taskSelectionLimit}).</p>
      )}
      <fieldset className="view-tabs">
        <legend className="sr-only">Task layout</legend>
        {Object.entries(viewLayouts).map(([key, { label, icon: Icon }]) => (
          <button
            type="button"
            key={key}
            aria-pressed={layout === key}
            onClick={() => {
              const next = new URLSearchParams(search);
              next.set("layout", key);
              setSearch(next);
            }}
          >
            <Icon size={14} aria-hidden /> {label}
          </button>
        ))}
      </fieldset>
      {!count ? (
        <p className="empty">Choose goals or projects to compare their tasks.</p>
      ) : (
        tasks &&
        (tasks.length ? (
          <TaskComparison
            key={`${selection.goalIds}|${selection.projectIds}`}
            tasks={tasks}
            projects={active}
            layout={layout}
          />
        ) : (
          <p className="empty">No tasks in this selection.</p>
        ))
      )}
    </section>
  );
}

function TaskComparison({
  tasks,
  projects,
  layout,
}: {
  tasks: TaskDto[];
  projects: ProjectDto[];
  layout: ViewLayoutDto;
}) {
  const [expanded, setExpanded] = useState<string[]>([]);
  const titles = new Map(projects.map((project) => [project.id, project.title]));
  const children = new Map<string, TaskDto[]>();
  const parents: TaskDto[] = [];
  for (const task of tasks) {
    if (task.parentTaskId === null) parents.push(task);
    else {
      const list = children.get(task.parentTaskId) ?? [];
      list.push(task);
      children.set(task.parentTaskId, list);
    }
  }
  function visibleChildren(task: TaskDto) {
    return expanded.includes(task.id) ? (children.get(task.id) ?? []) : [];
  }
  function heading(task: TaskDto) {
    const open = expanded.includes(task.id);
    return (
      <div className="comparison-task" data-child={task.parentTaskId !== null}>
        <div>
          {children.has(task.id) && (
            <button
              type="button"
              className="icon-button comparison-disclosure"
              aria-label={`${open ? "Collapse" : "Expand"} subtasks for ${task.title}`}
              aria-expanded={open}
              onClick={() =>
                setExpanded(open ? expanded.filter((id) => id !== task.id) : [...expanded, task.id])
              }
            >
              <ChevronDown size={15} aria-hidden />
            </button>
          )}
          <strong>{task.title}</strong>
        </div>
        <Link to={planningProjectUrl(task.projectId)} className="comparison-project">
          {titles.get(task.projectId)}
        </Link>
        {layout === "roadmap" && (
          <span className="sr-only">
            {task.start && `Start ${formatDate(task.start)}. `}
            {task.end && `Due ${formatDate(task.end)}.`}
          </span>
        )}
      </div>
    );
  }

  if (layout === "board")
    return (
      <Board
        items={parents.map((task) => ({
          id: task.id,
          title: task.title,
          status: taskStatus[task.status],
          task,
        }))}
        card={({ task }) => (
          <div className="task-card">
            {heading(task)}
            {visibleChildren(task).map((child) => (
              <div className="comparison-board-child" key={child.id}>
                {heading(child)}
                <StatusPill status={taskStatus[child.status]} />
              </div>
            ))}
          </div>
        )}
      />
    );

  const visible = parents.flatMap((task) => [task, ...visibleChildren(task)]);
  if (layout === "roadmap") {
    const rows = visible.map((task) => ({
      id: task.id,
      title: task.title,
      status: taskStatus[task.status],
      start: task.start ?? "",
      due: task.end ?? "",
      task,
    }));
    return <Roadmap tasks={rows} allTasks={rows} disabled label={({ task }) => heading(task)} />;
  }

  return (
    <table className="dashboard-tasks comparison-table" aria-label="Selected tasks">
      <thead>
        <tr className="dashboard-labels">
          <th scope="col">Task</th>
          <th scope="col">Priority</th>
          <th scope="col">Status</th>
          <th scope="col">Due</th>
        </tr>
      </thead>
      <tbody>
        {visible.map((task) => (
          <tr key={task.id}>
            <td>{heading(task)}</td>
            <td className="capitalize">{task.priority}</td>
            <td>
              <StatusPill status={taskStatus[task.status]} />
            </td>
            <td>{formatDate(task.end ?? "")}</td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}
