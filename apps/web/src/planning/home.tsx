import type { ProjectDto } from "@milestones/contracts";
import type { SharedAccess } from "@web/planning/data";
import { colorValue, type ProgressMap } from "@web/planning/directory";
import { projectScopes, useHomeSettings } from "@web/planning/home-settings";
import { type GoalItem, Goals, ProjectCard, type ProjectItem } from "@web/planning/lists";
import { type OpenTask, type OpenTaskAccess, OpenTasks } from "@web/planning/open-tasks";
import { Modal } from "@web/workspace/controls";
import { HomeOrder } from "@web/workspace/dialogs";
import { HomeHeader, RangeSelect } from "@web/workspace/home";
import { sections } from "@web/workspace/model";
import { type ReactNode, useState } from "react";
import { Link } from "react-router-dom";

function inScope({ archived, status }: ProjectItem, scope: (typeof projectScopes)[number]) {
  if (scope === "All") return true;
  if (scope === "Archived") return archived;
  const states = { "In Progress": "inProgress", Icebox: "open", Completed: "completed" };
  return !archived && status === states[scope];
}

type Props<Task extends OpenTask> = OpenTaskAccess<Task> & {
  goals: GoalItem[];
  projects: ProjectItem[];
  progress?: ProgressMap;
  /** Absent while only the cached directory is on screen. */
  live?: Pick<ProjectDto, "id" | "title" | "archived" | "goalId">[];
  loaded: boolean;
  actions?: ReactNode;
  status: ReactNode;
  add: ReactNode;
  shared?: SharedAccess;
  invitations?: ReactNode;
};

export function Home<Task extends OpenTask>({
  goals,
  projects,
  progress,
  live,
  loaded,
  actions,
  status,
  add,
  shared,
  invitations,
  ...tasks
}: Props<Task>) {
  const { settings, save } = useHomeSettings();
  const [customizing, setCustomizing] = useState(false);
  const goalItems = new Map(goals.map((item) => [item.id, item]));
  const visible = projects.filter((item) => inScope(item, settings.projects));

  const content = {
    Goals: (
      <section key="Goals" className="home-goals">
        <header className="section-heading">
          <h2>Goals</h2>
          <Link to="/goals">All Goals</Link>
        </header>
        <Goals goals={goals} projects={projects} />
      </section>
    ),
    "Tasks Due": live && (
      <OpenTasks
        key="Tasks Due"
        {...tasks}
        projects={live}
        colors={
          new Map(
            live.map(({ id, goalId }) => [id, colorValue(goalItems.get(goalId ?? "")?.color)])
          )
        }
        range={settings.due}
        setRange={(due) => save({ due })}
        assigned={settings.assigned}
        setAssigned={(assigned) => save({ assigned })}
        shared={Boolean(shared?.size)}
      />
    ),
    Projects: (
      <section key="Projects" className="home-projects">
        <header className="section-heading">
          <h2>Projects</h2>
          <RangeSelect
            label="Project status"
            value={settings.projects}
            options={projectScopes}
            change={(scope) => save({ projects: scope })}
          />
        </header>
        <div className="project-list">
          {visible.map((project) => (
            <ProjectCard
              key={project.id}
              project={project}
              goal={project.goalId ? goalItems.get(project.goalId) : undefined}
              progress={progress}
              sharedBy={shared?.get(project.id)?.owner}
              showStatus={settings.projects === "All"}
            />
          ))}
          {!visible.length && (
            <p className="empty">
              {projects.length ? "No projects with this status" : "No projects yet"}
            </p>
          )}
        </div>
      </section>
    ),
  };

  return (
    <>
      <HomeHeader customize={() => setCustomizing(true)} add={add}>
        {actions}
      </HomeHeader>
      {status}
      {invitations}
      {loaded && (
        <div className="home-sections" data-default={settings.sections.join() === sections.join()}>
          {settings.sections.map((section) => content[section])}
        </div>
      )}
      {customizing && (
        <Modal title="Customize Home" variant="small-dialog" close={() => setCustomizing(false)}>
          <div className="dialog-form">
            <HomeOrder sections={settings.sections} save={(order) => save({ sections: order })} />
            <button type="button" className="primary" onClick={() => setCustomizing(false)}>
              Done
            </button>
          </div>
        </Modal>
      )}
    </>
  );
}
