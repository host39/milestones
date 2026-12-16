import type { GoalDto, ProjectDto, TaskDto } from "@milestones/contracts";
import { planningProjectUrl } from "@web/planning/view-path";
import { Progress, StatusPill } from "@web/workspace/controls";
import { GoalCards } from "@web/workspace/home";
import { formatDate } from "@web/workspace/model";
import { goalUrl } from "@web/workspace/navigation";
import { ChevronDown, ChevronRight, Folder, House } from "lucide-react";
import { Link } from "react-router-dom";

const projectStatus = { open: "Todo", inProgress: "In Progress", completed: "Done" } as const;
export const taskStatus = { todo: "Todo", inProgress: "In Progress", done: "Done" } as const;

type Props = {
  goals: GoalDto[];
  projects: ProjectDto[];
  goal?: GoalDto;
  project?: ProjectDto;
};

export function Tree({ goals, projects, goal, project, close }: Props & { close?: () => void }) {
  const visible = projects.filter((item) => item.goalId === (goal?.id ?? null));
  function projectLink(item: ProjectDto) {
    return (
      <div
        key={item.id}
        className={item === project ? "tree-row project-row active" : "tree-row project-row"}
      >
        <Folder size={14} aria-hidden />
        <Link to={planningProjectUrl(item.id)} onClick={close}>
          {item.title}
        </Link>
      </div>
    );
  }
  return (
    <nav className="tree" aria-label="Goals and projects">
      <Link to="/" className={goal || project ? "tree-link" : "tree-link active"} onClick={close}>
        <House size={15} />
        Home
      </Link>
      {goals.map((item) => (
        <div key={item.id}>
          <div className={goal === item && !project ? "tree-row active" : "tree-row"}>
            {item === goal ? <ChevronDown size={15} /> : <ChevronRight size={15} />}
            <Link to={goalUrl(item.id)} onClick={close}>
              {item.title}
            </Link>
          </div>
          {item === goal && visible.map(projectLink)}
        </div>
      ))}
      {!goal && visible.map(projectLink)}
    </nav>
  );
}

export function Goals({ goals, projects }: Props) {
  if (!goals.length) return <p className="empty">No goals yet</p>;
  const cards = {
    goals: goals.map(({ id, title, description, color }) => ({
      id,
      title,
      description,
      color: color ? `rgb(${color.join(",")})` : undefined,
    })),
    projects: projects.flatMap(({ goalId, status, archived }) =>
      goalId && !archived ? [{ goal: goalId, status: projectStatus[status] }] : []
    ),
  };
  return <GoalCards data={cards} />;
}

export function Projects({ goals, projects, goal }: Props) {
  const names = new Map(goals.map((item) => [item.id, item.title]));
  const visible = goal ? projects.filter((item) => item.goalId === goal.id) : projects;
  if (!visible.length) return <p className="empty">No projects yet</p>;
  return (
    <div className="project-list">
      {visible.map((item) => (
        <Link key={item.id} className="project-card" to={planningProjectUrl(item.id)}>
          <span className="card-title">
            <strong>{item.title}</strong>
            {item.archived ? (
              <span className="status">Archived</span>
            ) : (
              <StatusPill status={item.status === "open" ? "Icebox" : projectStatus[item.status]} />
            )}
          </span>
          {!goal && item.goalId && <small className="project-mark">{names.get(item.goalId)}</small>}
        </Link>
      ))}
    </div>
  );
}

type TaskListProps = {
  tasks: TaskDto[];
  edit?: (task: TaskDto) => void;
  disabled: boolean;
};

export function Tasks({ tasks, edit, disabled }: TaskListProps) {
  if (!tasks.length) return <p className="empty">No tasks yet</p>;
  return (
    <>
      <div className="section-heading">
        <h2>Tasks</h2>
        <Progress
          done={tasks.filter((item) => item.status === "done").length}
          total={tasks.length}
        />
      </div>
      <div className="dashboard-tasks">
        <div className="dashboard-row dashboard-labels">
          <span>Task</span>
          <span>Priority</span>
          <span>Status</span>
          <span>Due</span>
        </div>
        {tasks.map((task) => (
          <div className="dashboard-row" key={task.id}>
            {edit ? (
              <button
                type="button"
                className="task-cell task-name"
                aria-haspopup="dialog"
                disabled={disabled}
                onClick={() => edit(task)}
              >
                {task.title}
              </button>
            ) : (
              <strong className="task-cell">{task.title}</strong>
            )}
            <small className="capitalize">{task.priority}</small>
            <StatusPill status={taskStatus[task.status]} />
            <small>{formatDate(task.end ?? "")}</small>
          </div>
        ))}
      </div>
    </>
  );
}
