import type { GoalDto, ProjectDto } from "@milestones/contracts";
import { colorValue, type ProgressMap } from "@web/planning/directory";
import { ProjectHealth, ProjectProgress, ProjectState } from "@web/planning/lists";
import { formatDate } from "@web/workspace/model";
import { goalUrl } from "@web/workspace/navigation";
import type { CSSProperties, ReactNode } from "react";
import { Link } from "react-router-dom";

function dateRange({ start, end }: ProjectDto) {
  if (start && end) return `${formatDate(start)} to ${formatDate(end)}`;
  if (end) return `Ends ${formatDate(end)}`;
  if (start) return `Starts ${formatDate(start)}`;
}

export function ProjectHeader({
  project,
  goal,
  progress,
  children,
}: {
  project: ProjectDto;
  goal?: GoalDto;
  progress?: ProgressMap;
  children: ReactNode;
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
        )}{" "}
        / {project.title}
      </p>
      <header className="page-header project-header">
        <div className="project-heading">
          <div>
            <h1>{project.title}</h1>
            {project.description && <p>{project.description}</p>}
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
        <div className="header-actions">{children}</div>
      </header>
    </>
  );
}
