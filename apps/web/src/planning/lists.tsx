import type { ProjectDto } from "@milestones/contracts";
import { colorValue, type ProgressMap } from "@web/planning/directory";
import type { HomeDirectory } from "@web/planning/home-cache";
import { planningProjectUrl } from "@web/planning/view-path";
import { Progress, StatusPill } from "@web/workspace/controls";
import { GoalCards } from "@web/workspace/home";
import { today } from "@web/workspace/model";
import { ProjectDeadline } from "@web/workspace/project-deadline";
import type { CSSProperties } from "react";
import { Link } from "react-router-dom";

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

export type GoalItem = HomeDirectory["goals"][number] & { description?: string };
export type ProjectItem = HomeDirectory["projects"][number] & Partial<Pick<ProjectDto, "end">>;

export function Goals({ goals, projects }: { goals: GoalItem[]; projects: ProjectItem[] }) {
  if (!goals.length) return <p className="empty">No goals yet</p>;
  const cards = {
    goals: goals.map(({ id, title, description, color }) => ({
      id,
      title,
      description: description ?? "",
      color: colorValue(color),
    })),
    projects: projects.flatMap(({ goalId, status, archived }) =>
      goalId && !archived ? [{ goal: goalId, status: projectStatus[status] }] : []
    ),
  };
  return <GoalCards data={cards} />;
}

export function ProjectState({ project }: { project: ProjectItem }) {
  if (project.archived) return <span className="status">Archived</span>;
  return (
    <StatusPill status={project.status === "open" ? "Icebox" : projectStatus[project.status]} />
  );
}

export function ProjectHealth({
  project,
  progress,
}: {
  project: ProjectItem;
  progress?: ProgressMap;
}) {
  const row = progress?.get(project.id);
  if (!row || project.archived || project.status !== "inProgress") return null;
  return row.overdue || (project.end && project.end < today) ? (
    <small className="risk">At Risk</small>
  ) : (
    <small className="on-track">On Track</small>
  );
}

export function ProjectProgress({
  project,
  progress,
}: {
  project: ProjectItem;
  progress?: ProgressMap;
}) {
  const row = progress?.get(project.id);
  return row?.progress.total ? <Progress {...row.progress} /> : null;
}

export function ProjectCard({
  project,
  goal,
  progress,
  sharedBy,
  showStatus,
}: {
  project: ProjectItem;
  goal?: GoalItem;
  progress?: ProgressMap;
  /** The owner, when someone else shares it. */
  sharedBy?: string;
  showStatus?: boolean;
}) {
  return (
    <Link className="project-card" to={planningProjectUrl(project.id)}>
      <span className="card-title">
        <strong>{project.title}</strong>
        {showStatus && <ProjectState project={project} />}
        <ProjectHealth project={project} progress={progress} />
      </span>
      <ProjectProgress project={project} progress={progress} />
      {(goal || sharedBy || (project.end && !project.archived)) && (
        <span className="card-foot">
          {goal && (
            <small
              className="project-mark"
              style={{ "--project-color": colorValue(goal.color) } as CSSProperties}
            >
              {goal.title}
            </small>
          )}
          {sharedBy && <small>Shared by {sharedBy}</small>}
          {project.end && !project.archived && (
            <ProjectDeadline date={project.end} status={project.status} />
          )}
        </span>
      )}
    </Link>
  );
}
