import {
  type GoalDto,
  goalSchema,
  type ProjectDto,
  projectSchema,
  type TaskDto,
  type ViewLayoutDto,
} from "@milestones/contracts";
import { type TaskSelection, taskSelectionLimit } from "@web/api/planning";
import type { ComparisonScope, SharedAccess } from "@web/planning/data";
import type { ProgressMap } from "@web/planning/directory";
import { LayoutTabs, useLayoutParam } from "@web/planning/layout-tabs";
import { taskStatus } from "@web/planning/lists";
import { type ProjectMove, ProjectOverview } from "@web/planning/project-overview";
import { planningProjectUrl } from "@web/planning/view-path";
import { Board } from "@web/workspace/board";
import { StatusPill } from "@web/workspace/controls";
import { formatDate } from "@web/workspace/model";
import { Roadmap } from "@web/workspace/roadmap";
import { ChevronDown } from "lucide-react";
import { useState } from "react";
import { Link, useSearchParams } from "react-router-dom";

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

export function selectionTitle({ goalIds, projectIds }: TaskSelection) {
  const parts = [
    [goalIds.length, "Goal"],
    [projectIds.length, "Project"],
  ] as const;
  const names = parts.flatMap(([count, name]) =>
    count ? [`${count} ${name}${count === 1 ? "" : "s"}`] : []
  );
  return names.join(" and ") || "Selection";
}

type Props = {
  goals: GoalDto[];
  projects: ProjectDto[];
  scope: ComparisonScope;
  tasks?: TaskDto[];
  selectedProjects?: ProjectDto[];
  progress?: ProgressMap;
  shared?: SharedAccess;
  move: ProjectMove;
  owner: string;
  disabled: boolean;
  canWrite: () => boolean;
  expire: () => void;
};

export function Comparison({
  goals,
  projects,
  scope: { mode, selection },
  tasks,
  selectedProjects,
  ...overview
}: Props) {
  const [search, setSearch] = useSearchParams();
  const showingTasks = mode === "tasks";
  const layout = useLayoutParam(showingTasks ? "table" : "board");
  const count = selection.goalIds.length + selection.projectIds.length;
  if (!count) return <p className="empty">Tick goals or projects to see them together</p>;

  function show(value: ComparisonScope["mode"]) {
    const next = new URLSearchParams(search);
    next.set("mode", value);
    next.delete("layout");
    setSearch(next);
  }

  function result() {
    if (!showingTasks)
      return (
        selectedProjects && (
          <ProjectOverview
            {...overview}
            projects={selectedProjects}
            goals={new Map(goals.map((goal) => [goal.id, goal]))}
            layout={layout}
            groupByGoal
          />
        )
      );
    if (!tasks) return null;
    if (!tasks.length) return <p className="empty">No tasks in this selection</p>;
    return (
      <TaskComparison
        key={`${selection.goalIds}|${selection.projectIds}`}
        tasks={tasks}
        projects={projects}
        layout={layout}
      />
    );
  }

  return (
    <section className="task-comparison" aria-label="Work comparison">
      <div className="comparison-tabs">
        <LayoutTabs
          label={showingTasks ? "Task layout" : "Project layout"}
          layout={layout}
          order={["board", "table", "roadmap"]}
        />
        {!selection.projectIds.length && (
          <fieldset className="view-tabs">
            <legend className="sr-only">Compare</legend>
            <button type="button" aria-pressed={!showingTasks} onClick={() => show("projects")}>
              Projects
            </button>
            <button type="button" aria-pressed={showingTasks} onClick={() => show("tasks")}>
              Tasks
            </button>
          </fieldset>
        )}
      </div>
      {count === taskSelectionLimit && (
        <p role="status">Selection limit reached ({taskSelectionLimit})</p>
      )}
      {result()}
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
