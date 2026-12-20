import type { HomeDirectory } from "@web/planning/home-cache";
import { planningProjectUrl } from "@web/planning/view-path";
import { StatusPill } from "@web/workspace/controls";
import { GoalCards } from "@web/workspace/home";
import { goalUrl } from "@web/workspace/navigation";
import { ProjectDeadline } from "@web/workspace/project-deadline";
import { ChevronDown, ChevronRight, Folder, House, Layers } from "lucide-react";
import { Link, NavLink } from "react-router-dom";

export const projectStatus = {
  open: "Todo",
  inProgress: "In Progress",
  completed: "Done",
} as const;
export const taskStatus = { todo: "Todo", inProgress: "In Progress", done: "Done" } as const;
export const taskPriority = {
  low: "Low",
  medium: "Medium",
  high: "High",
  urgent: "Urgent",
} as const;

type Goal = HomeDirectory["goals"][number] & { description?: string };
type Project = HomeDirectory["projects"][number] & { end?: string | null };
type Props = { goals: Goal[]; projects: Project[]; goal?: Goal; project?: Project };

export function Tree({
  goals,
  projects,
  goal,
  project,
  comparing,
  close,
}: Props & {
  comparing?: boolean;
  close?: () => void;
}) {
  const visible = projects.filter((item) => item.goalId === (goal?.id ?? null));
  function projectLink(item: Project) {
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
      <Link
        to="/"
        className={goal || project || comparing ? "tree-link" : "tree-link active"}
        onClick={close}
      >
        <House size={15} />
        Home
      </Link>
      <NavLink to="/selection" className="tree-link" end onClick={close}>
        <Layers size={15} aria-hidden />
        Compare work
      </NavLink>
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
      description: description ?? "",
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
  const counts = { open: 0, inProgress: 0, completed: 0 };
  for (const project of visible) {
    if (!project.archived) counts[project.status]++;
  }
  return (
    <div className="project-list">
      {goal && (
        <ul className="goal-project-counts" aria-label="Project Status Counts">
          <li>{counts.open} Todo</li>
          <li>{counts.inProgress} In Progress</li>
          <li>{counts.completed} Done</li>
        </ul>
      )}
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
          {item.end && !item.archived && <ProjectDeadline date={item.end} status={item.status} />}
          {!goal && item.goalId && <small className="project-mark">{names.get(item.goalId)}</small>}
        </Link>
      ))}
    </div>
  );
}
