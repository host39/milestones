import { Board, type Placement } from "@web/workspace/board";
import { Progress } from "@web/workspace/controls";
import { type Kind, ProjectOptions } from "@web/workspace/dialogs";
import { FilterBar, filterProjects, filterTasks } from "@web/workspace/filters";
import { GoalCounts } from "@web/workspace/home";
import {
  canMoveProject,
  fields,
  type Goal as GoalData,
  layouts,
  type Project,
  type Task,
  taskCounts,
  today,
  type View,
  type Workspace,
} from "@web/workspace/model";
import { goalUrl, projectUrl } from "@web/workspace/navigation";
import { Roadmap } from "@web/workspace/roadmap";
import { Empty, ProjectCard, sortTasks, Table, TaskCard } from "@web/workspace/views";
import { ChevronDown, Goal, Layers, List, Plus, Settings2, SquareKanban } from "lucide-react";
import { type CSSProperties, useState } from "react";
import { Link, useLocation, useParams, useSearchParams } from "react-router-dom";

const viewIcons = { Table: List, Board: SquareKanban, Roadmap: Layers };

function ViewOptions({
  view,
  change,
  project,
  edit,
}: {
  view: View;
  change: (view: View) => void;
  project?: Project;
  edit: (project: Project) => void;
}) {
  const groups = ["Status", "Project", "Priority", "None"] as const;
  const sorts = ["Default", "Due", "Title"] as const;
  return (
    <details className="view-options">
      <summary className="control">
        <Settings2 size={14} /> Display <ChevronDown size={12} />
      </summary>
      <div className="display-menu">
        <label>
          Layout
          <select
            value={view.layout}
            onChange={(event) =>
              change({ ...view, layout: layouts[event.currentTarget.selectedIndex] })
            }
          >
            {layouts.map((layout) => (
              <option key={layout}>{layout}</option>
            ))}
          </select>
        </label>
        <label>
          Group By
          <select
            value={view.group}
            onChange={(event) =>
              change({ ...view, group: groups[event.currentTarget.selectedIndex] })
            }
          >
            {groups.map((group) => (
              <option key={group}>{group}</option>
            ))}
          </select>
        </label>
        <label>
          Sort By
          <select
            value={view.sort}
            onChange={(event) =>
              change({ ...view, sort: sorts[event.currentTarget.selectedIndex] })
            }
          >
            {sorts.map((sort) => (
              <option key={sort}>{sort}</option>
            ))}
          </select>
        </label>
        <fieldset>
          <legend>Visible Fields</legend>
          {fields.map((field) => (
            <label key={field}>
              <input
                type="checkbox"
                checked={view.columns.includes(field)}
                onChange={(event) =>
                  change({
                    ...view,
                    columns: event.currentTarget.checked
                      ? fields.filter((item) => item === field || view.columns.includes(item))
                      : view.columns.filter((item) => item !== field),
                  })
                }
              />{" "}
              {field}
            </label>
          ))}
        </fieldset>
        <label>
          <input
            type="checkbox"
            checked={view.sums}
            onChange={(event) => change({ ...view, sums: event.currentTarget.checked })}
          />{" "}
          Sum Estimates
        </label>
        <label>
          <input
            type="checkbox"
            checked={view.slice}
            onChange={(event) => change({ ...view, slice: event.currentTarget.checked })}
          />{" "}
          Slice by Priority
        </label>
        {project && <ProjectOptions project={project} save={edit} />}
      </div>
    </details>
  );
}

type Props = {
  title: string;
  data: Workspace;
  goal?: GoalData;
  project?: Project;
  views: View[];
  selected: { goals: string[]; projects: string[] };
  add: (kind: Kind, project?: string, status?: Task["status"]) => void;
  openTask: (task: Task) => void;
  editTask: (task: Task, place?: Placement) => void;
  editProject: (project: Project, place?: Placement) => void;
  setDates: (task: Task) => void;
  ask: () => void;
};

export function ProjectScreen({
  title,
  data,
  goal,
  project,
  views,
  selected,
  add,
  openTask,
  editTask,
  editProject,
  setDates,
  ask,
}: Props) {
  const [draft, setDraft] = useState<{ key: string; view: View }>();
  const [slice, setSlice] = useState("All");
  const location = useLocation();
  const { projectId, goalId, viewId } = useParams();
  const [params] = useSearchParams();
  const selection = location.pathname === "/selection";
  const baseView = views.find((item) => item.id === (viewId ?? params.get("view"))) ?? views[0];
  const viewKey = `${projectId ?? goalId ?? location.pathname}:${baseView.id}`;
  const view = draft?.key === viewKey ? draft.view : baseView;
  const changed = draft?.key === viewKey && JSON.stringify(view) !== JSON.stringify(baseView);
  const selectedProjects = selection && selected.projects.length > 0;
  const pickedProjects = project ? [project] : data.projects.filter(isPicked);
  const pickedIds = new Set(pickedProjects.map((item) => item.id));
  const tasks = data.tasks.filter((item) => pickedIds.has(item.project));
  const projectsMode = !project && !selectedProjects;
  const visibleTasks = filterTasks(tasks, data, view.filter).filter(
    (item) => !view.slice || slice === "All" || item.priority === slice
  );
  function isPicked(item: Project) {
    if (selectedProjects) return selected.projects.includes(item.id);
    if (selection) return selected.goals.includes(item.goal);
    return item.goal === goal?.id;
  }

  function viewUrl(id: string) {
    if (project) return projectUrl(project.id, id);
    const next = new URLSearchParams(params);
    next.set("view", id);
    return `${location.pathname}?${next}`;
  }

  const taskProps = {
    data,
    tasks: visibleTasks,
    view,
    project: project?.id,
    open: openTask,
    edit: editTask,
    add: (id?: string, status?: Task["status"]) => add("Task", id, status),
  };
  const projectList = filterProjects(pickedProjects, data, view.filter);

  function renderHeader() {
    const showGoal = goal && !project;
    const kind = projectsMode ? "Project" : "Task";
    const breadcrumb = selection ? "Selection" : title;
    return (
      <>
        <div className="eyebrow">
          <Link to="/goals">Goals</Link> /{" "}
          {project && goal ? <Link to={goalUrl(goal.id)}>{goal.title}</Link> : breadcrumb}
          {project && ` / ${project.title}`}
        </div>
        <header className="page-header project-header">
          <div className="project-heading">
            {showGoal && (
              <span
                className="goal-icon"
                style={{ "--project-color": goal.color } as CSSProperties}
              >
                <Goal size={23} />
              </span>
            )}
            <div>
              <h1>{title}</h1>
              {showGoal && goal.description && <p>{goal.description}</p>}
            </div>
          </div>
          {project && (
            <div className="project-progress">
              <Progress {...taskCounts(tasks)} />
              {tasks.some((item) => item.status !== "Done" && item.due && item.due < today) && (
                <span className="risk">At Risk</span>
              )}
            </div>
          )}
          {showGoal && <GoalCounts projects={pickedProjects} />}
          <button type="button" className="primary" onClick={() => add(kind, project?.id)}>
            <Plus size={16} /> New {kind}
          </button>
        </header>
      </>
    );
  }

  function renderLayout() {
    if (view.layout === "Roadmap") {
      return (
        <Roadmap
          tasks={visibleTasks}
          allTasks={data.tasks}
          edit={editTask}
          open={openTask}
          dates={setDates}
        />
      );
    }
    if (projectsMode) return renderProjects();
    if (view.layout !== "Board") return <Table {...taskProps} />;
    return (
      <Board
        items={sortTasks(visibleTasks, view.sort)}
        sorted={view.sort !== "Default"}
        addLabel="Add Card"
        limit={3}
        add={(status) => add("Task", project?.id, status)}
        move={(item, status, place) => editTask({ ...item, status }, place)}
        card={(item, drag) => (
          <TaskCard task={item} tasks={data.tasks} open={openTask} drag={drag} />
        )}
      />
    );
  }

  function renderProjects() {
    if (view.layout === "Board") {
      return (
        <Board
          items={projectList}
          label={(status) => (status === "Todo" ? "Icebox" : status)}
          addLabel="Add Project"
          canAdd={(status) => status !== "Done"}
          canMove={canMoveProject}
          add={(status) => add("Project", undefined, status)}
          move={(item, status, place) => editProject({ ...item, status }, place)}
          card={(item, drag) => <ProjectCard project={item} data={data} drag={drag} />}
        />
      );
    }
    if (!projectList.length) {
      return <Empty label="No projects to show" action="Add Project" add={() => add("Project")} />;
    }
    return (
      <div className="project-list">
        {projectList.map((entry) => (
          <ProjectCard key={entry.id} project={entry} data={data} />
        ))}
      </div>
    );
  }

  return (
    <>
      {renderHeader()}
      <nav className="view-tabs" aria-label="Views">
        {views.map((entry) => {
          const Icon = viewIcons[entry.layout];
          return (
            <Link
              key={entry.id}
              to={viewUrl(entry.id)}
              aria-current={entry.id === baseView.id ? "page" : undefined}
            >
              <Icon size={14} /> {entry.title}
            </Link>
          );
        })}
        {project && (
          <button type="button" onClick={() => add("View")}>
            <Plus size={14} /> <span>New View</span>
          </button>
        )}
      </nav>
      <FilterBar
        value={view.filter}
        onChange={(filter) => setDraft({ key: viewKey, view: { ...view, filter } })}
        ask={ask}
      >
        {changed && project && (
          <div className="unsaved">
            <span>Unsaved</span>
            <button type="button" className="control" onClick={() => setDraft(undefined)}>
              Discard
            </button>
            <button
              type="button"
              className="control"
              onClick={() => {
                editProject({
                  ...project,
                  views: project.views.map((entry) => (entry.id === view.id ? view : entry)),
                });
                setDraft(undefined);
              }}
            >
              Save View
            </button>
          </div>
        )}
        <ViewOptions
          view={view}
          change={(next) => setDraft({ key: viewKey, view: next })}
          project={project}
          edit={editProject}
        />
      </FilterBar>
      {view.slice && (
        <label className="slice">
          Priority{" "}
          <select value={slice} onChange={(event) => setSlice(event.currentTarget.value)}>
            {["All", "Urgent", "High", "Medium", "Low"].map((item) => (
              <option key={item}>{item}</option>
            ))}
          </select>
        </label>
      )}
      {renderLayout()}
    </>
  );
}
