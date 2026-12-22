import type { GoalDto, ProjectDto } from "@milestones/contracts";
import type { SharedAccess } from "@web/planning/data";
import { colorValue, type ProgressMap } from "@web/planning/directory";
import { LayoutTabs, useLayoutParam } from "@web/planning/layout-tabs";
import { type GoalItem, type ProjectItem, projectStatus } from "@web/planning/lists";
import { type ProjectMove, ProjectOverview } from "@web/planning/project-overview";
import { LatestState } from "@web/planning/status-updates";
import { GoalCounts } from "@web/workspace/home";
import { Goal } from "lucide-react";
import type { CSSProperties, ReactNode } from "react";
import { Link } from "react-router-dom";

export function GoalHeader({
  goal,
  projects,
  sharedBy,
  children,
}: {
  goal: GoalItem;
  projects: ProjectItem[];
  /** The owner, when someone else shares it. */
  sharedBy?: string;
  children?: ReactNode;
}) {
  const active = projects
    .filter((project) => project.goalId === goal.id && !project.archived)
    .map(({ status }) => ({ status: projectStatus[status] }));
  return (
    <>
      <p className="eyebrow">
        <Link to="/goals">Goals</Link> / {goal.title}
      </p>
      <header className="page-header project-header">
        <div className="project-heading">
          <span
            className="goal-icon"
            style={{ "--project-color": colorValue(goal.color) } as CSSProperties}
          >
            <Goal size={23} aria-hidden />
          </span>
          <div>
            <h1>{goal.title}</h1>
            {goal.description && <p>{goal.description}</p>}
            {sharedBy && <small>Shared by {sharedBy}</small>}
          </div>
        </div>
        <LatestState id={goal.id} />
        <GoalCounts projects={active} />
        {children && <div className="header-actions">{children}</div>}
      </header>
    </>
  );
}

export function GoalProjects({
  goal,
  projects,
  ...props
}: {
  goal: GoalDto;
  projects: ProjectDto[];
  progress?: ProgressMap;
  shared?: SharedAccess;
  move: ProjectMove;
  add?: () => void;
  owner: string;
  disabled: boolean;
  canWrite: () => boolean;
  expire: () => void;
}) {
  const layout = useLayoutParam("board");
  return (
    <>
      <LayoutTabs label="Project layout" layout={layout} order={["board", "table", "roadmap"]} />
      <ProjectOverview
        {...props}
        projects={projects.filter((project) => project.goalId === goal.id)}
        goals={new Map([[goal.id, goal]])}
        layout={layout}
        groupByGoal={false}
      />
    </>
  );
}
