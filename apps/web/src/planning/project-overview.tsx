import type { ProjectDto, ViewLayoutDto } from "@milestones/contracts";
import { ProjectComparisonRoadmap } from "@web/planning/comparison-roadmap";
import type { SharedAccess } from "@web/planning/data";
import type { ProgressMap } from "@web/planning/directory";
import {
  type GoalItem,
  ProjectCard,
  ProjectHealth,
  ProjectProgress,
  ProjectState,
  projectStatus,
} from "@web/planning/lists";
import { planningProjectUrl } from "@web/planning/view-path";
import { Board } from "@web/workspace/board";
import { formatDate, type Status } from "@web/workspace/model";
import { Link } from "react-router-dom";

export type ProjectMove = (project: ProjectDto, status: "open" | "inProgress") => void;

type Props = {
  projects: ProjectDto[];
  goals: ReadonlyMap<string, GoalItem>;
  layout: ViewLayoutDto;
  /** Names each project's goal, and groups the roadmap by goal. */
  groupByGoal: boolean;
  progress?: ProgressMap;
  shared?: SharedAccess;
  move?: ProjectMove;
  add?: () => void;
  owner: string;
  disabled: boolean;
  canWrite: () => boolean;
  expire: () => void;
};

const boardStatus: Partial<Record<Status, "open" | "inProgress">> = {
  Todo: "open",
  "In Progress": "inProgress",
};

export function ProjectOverview({
  projects,
  goals,
  layout,
  groupByGoal,
  progress,
  shared,
  move,
  add,
  ...access
}: Props) {
  const goalOf = (project: ProjectDto) =>
    groupByGoal && project.goalId ? goals.get(project.goalId) : undefined;
  if (layout === "table")
    return <ProjectTable projects={projects} goalOf={goalOf} progress={progress} shared={shared} />;

  const active = projects.filter((project) => !project.archived);
  if (layout === "roadmap")
    return (
      <ProjectComparisonRoadmap
        key={active
          .map(({ id }) => id)
          .sort()
          .join(",")}
        projects={active}
        titles={new Map([...goals].map(([id, { title }]) => [id, title]))}
        group={groupByGoal}
        shared={shared}
        {...access}
      />
    );

  const rows = active.map((project) => ({
    id: project.id,
    title: project.title,
    status: projectStatus[project.status],
    project,
  }));
  return (
    <Board
      items={rows}
      sorted
      busy={access.disabled}
      label={(status) => (status === "Todo" ? "Icebox" : status)}
      addLabel="Add Project"
      canAdd={(status) => status === "Todo"}
      canMove={({ id, status }, target) =>
        status !== "Done" && target !== "Done" && !shared?.has(id)
      }
      add={add}
      move={
        move &&
        (({ project }, target) => {
          const status = boardStatus[target];
          if (status && status !== project.status) move(project, status);
        })
      }
      card={({ project }) => (
        <ProjectCard
          project={project}
          goal={goalOf(project)}
          progress={progress}
          sharedBy={shared?.get(project.id)?.owner}
        />
      )}
    />
  );
}

function ProjectTable({
  projects,
  goalOf,
  progress,
  shared,
}: Pick<Props, "projects" | "progress" | "shared"> & {
  goalOf: (project: ProjectDto) => GoalItem | undefined;
}) {
  if (!projects.length) return <p className="empty">No projects yet</p>;
  return (
    <>
      <div className="table-scroll">
        <table aria-label="Projects">
          <thead>
            <tr>
              <th scope="col">Project</th>
              <th scope="col">Status</th>
              <th scope="col">Progress</th>
              <th scope="col">Start</th>
              <th scope="col">End</th>
            </tr>
          </thead>
          <tbody>
            {projects.map((project) => (
              <tr key={project.id}>
                <th scope="row">
                  <Link className="task-name" to={planningProjectUrl(project.id)}>
                    {project.title}
                  </Link>
                  {goalOf(project) && <small> {goalOf(project)?.title}</small>}
                </th>
                <td>
                  <ProjectState project={project} />
                </td>
                <td>
                  <ProjectProgress project={project} progress={progress} />{" "}
                  <ProjectHealth project={project} progress={progress} />
                </td>
                <td>{formatDate(project.start ?? "")}</td>
                <td>{formatDate(project.end ?? "")}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      <div className="mobile-cards">
        {projects.map((project) => (
          <ProjectCard
            key={project.id}
            project={project}
            goal={goalOf(project)}
            progress={progress}
            sharedBy={shared?.get(project.id)?.owner}
            showStatus
          />
        ))}
      </div>
    </>
  );
}
