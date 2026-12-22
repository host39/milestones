import type { ProjectDto } from "@milestones/contracts";
import { colorValue, type ProgressMap } from "@web/planning/directory";
import {
  type GoalItem,
  ProjectHealth,
  type ProjectItem,
  ProjectProgress,
  ProjectState,
} from "@web/planning/lists";
import { formatDate } from "@web/workspace/model";
import { goalUrl } from "@web/workspace/navigation";
import type { CSSProperties, ReactNode } from "react";
import { Link } from "react-router-dom";

type HeaderProject = ProjectItem & Partial<Pick<ProjectDto, "start" | "description">>;

function dateRange({ start, end }: HeaderProject) {
  if (start && end) return `${formatDate(start)} to ${formatDate(end)}`;
  if (end) return `Ends ${formatDate(end)}`;
  if (start) return `Starts ${formatDate(start)}`;
}

export function ProjectHeader({
  project,
  goal,
  progress,
  sharedBy,
  children,
}: {
  project: HeaderProject;
  goal?: GoalItem;
  progress?: ProgressMap;
  /** The owner, when someone else shares it. */
  sharedBy?: string;
  children?: ReactNode;
}) {
  const dates = dateRange(project);
  return (
    <>
      <p className="eyebrow">
        {goal ? (
          <Link
            className="project-mark"
            style={{ "--project-color": colorValue(goal.color) } as CSSProperties}
            to={goalUrl(goal.id)}
          >
            {goal.title}
          </Link>
        ) : (
          <Link to="/goals">Goals</Link>
        )}
        <span> / {project.title}</span>
      </p>
      <header className="page-header project-header">
        <div className="project-heading">
          <div>
            <h1>{project.title}</h1>
            {project.description && <p>{project.description}</p>}
            {sharedBy && <small>Shared by {sharedBy}</small>}
          </div>
        </div>
        <div className="project-progress">
          <ProjectProgress project={project} progress={progress} />
          {dates && <small>{dates}</small>}
          {(project.archived || project.status !== "inProgress") && (
            <ProjectState project={project} />
          )}
          <ProjectHealth project={project} progress={progress} />
        </div>
        {children && <div className="header-actions">{children}</div>}
      </header>
    </>
  );
}
