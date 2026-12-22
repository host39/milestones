import type { ProjectDto, TaskDto } from "@milestones/contracts";
import { colorValue, type ProgressMap } from "@web/planning/directory";
import { projectScopes, useHomeSettings } from "@web/planning/home-settings";
import { type GoalItem, Goals, ProjectCard, type ProjectItem } from "@web/planning/lists";
import { OpenTasks } from "@web/planning/open-tasks";
import type { TaskEdit } from "@web/planning/task-editor";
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

type Props = {
  goals: GoalItem[];
  projects: ProjectItem[];
  progress?: ProgressMap;
  /** Absent while only the cached directory is on screen. */
  live?: ProjectDto[];
  loaded: boolean;
  owner: string;
  disabled: boolean;
  actions: ReactNode;
  status: ReactNode;
  add: () => void;
  edit: (draft: TaskEdit) => void;
  finish: (task: TaskDto) => void;
  expire: () => void;
  children: ReactNode;
};

export function Home({
  goals,
  projects,
  progress,
  live,
  loaded,
  actions,
  status,
  add,
  children,
  ...tasks
}: Props) {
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
      <HomeHeader customize={() => setCustomizing(true)} add={add} disabled={tasks.disabled}>
        {actions}
      </HomeHeader>
      {status}
      {loaded && (
        <>
          <div
            className="home-sections"
            data-default={settings.sections.join() === sections.join()}
          >
            {settings.sections.map((section) => content[section])}
          </div>
          {children}
        </>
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
