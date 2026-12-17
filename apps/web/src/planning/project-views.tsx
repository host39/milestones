import type { PatchTaskRequest, ProjectDto, TaskDto, ViewDto } from "@milestones/contracts";
import type { ApiError } from "@web/api/errors";
import type { usePlanning } from "@web/planning/data";
import { taskStatus } from "@web/planning/lists";
import { ProjectBoard } from "@web/planning/project-board";
import { ProjectTable } from "@web/planning/project-table";
import type { TaskEdit } from "@web/planning/task-editor";
import { TaskFilter } from "@web/planning/task-filter";
import { ViewEditor } from "@web/planning/view-editor";
import { viewLayouts } from "@web/planning/view-layout";
import { planningProjectUrl, planningViewUrl } from "@web/planning/view-path";
import { ViewSummary } from "@web/planning/view-summary";
import { Roadmap } from "@web/workspace/roadmap";
import { Plus } from "lucide-react";
import { useState } from "react";
import { Navigate, NavLink, useNavigate } from "react-router-dom";

type Props = {
  project: ProjectDto;
  tasks?: TaskDto[];
  views: ViewDto[];
  viewId?: string;
  filter: string;
  override?: string;
  filterError?: ApiError;
  applyFilter: (query: string) => void;
  restoreFilter: () => void;
  saving: boolean;
  edit: (draft: TaskEdit) => void;
  changeTask: ReturnType<typeof usePlanning>["changeTask"];
  moveTask: ReturnType<typeof usePlanning>["moveTask"];
  disabled: boolean;
  refresh: ReturnType<typeof usePlanning>["refresh"];
  expire: () => void;
};

function timelineRow(task: TaskDto) {
  return {
    id: task.id,
    title: task.title,
    status: taskStatus[task.status],
    start: task.start ?? "",
    due: task.end ?? "",
    task,
  };
}

type Row = ReturnType<typeof timelineRow>;

export function ProjectViews({
  project,
  tasks,
  views,
  viewId,
  filter,
  override,
  filterError,
  applyFilter,
  restoreFilter,
  saving,
  edit,
  changeTask,
  moveTask,
  disabled,
  refresh,
  expire,
}: Props) {
  const navigate = useNavigate();
  const [editing, setEditing] = useState<"new" | ViewDto>();
  const view = views.find((item) => item.id === viewId);

  if (!viewId && views[0])
    return <Navigate to={planningViewUrl(project.id, views[0].id)} replace />;

  function saved(id?: string, filterChanged?: boolean) {
    setEditing(undefined);
    if (id === viewId && filterChanged) restoreFilter();
    else if (id === viewId) void refresh();
    else if (id) navigate(planningViewUrl(project.id, id));
    else navigate(planningProjectUrl(project.id), { replace: true });
  }

  return (
    <>
      <nav className="view-tabs" aria-label="Views">
        {views.map((item) => {
          const Icon = viewLayouts[item.layout].icon;
          return (
            <NavLink key={item.id} to={planningViewUrl(project.id, item.id)} end>
              <Icon size={14} aria-hidden /> {item.title}
            </NavLink>
          );
        })}
        {!project.archived && (
          <button type="button" disabled={disabled} onClick={() => setEditing("new")}>
            <Plus size={14} aria-hidden /> New View
          </button>
        )}
        {!project.archived && view && (
          <button type="button" disabled={disabled} onClick={() => setEditing(view)}>
            Edit View
          </button>
        )}
      </nav>
      {view && (
        <TaskFilter query={filter} error={filterError} apply={applyFilter} disabled={saving} />
      )}
      {view?.layout === "table" && (
        <ViewSummary
          key={view.id}
          view={view}
          filter={override}
          ready={!disabled && tasks !== undefined && !filterError}
          expire={expire}
        />
      )}
      {view &&
        tasks &&
        !filterError &&
        (filter && !tasks.length ? (
          <p className="empty">No tasks match this filter.</p>
        ) : (
          <ProjectLayout
            view={view}
            archived={project.archived}
            disabled={disabled}
            tasks={tasks}
            edit={edit}
            changeTask={changeTask}
            moveTask={moveTask}
            refresh={refresh}
            filtered={Boolean(filter)}
          />
        ))}
      {!view && (
        <p className="empty">{viewId ? "This view could not be found." : "No saved views."}</p>
      )}
      {editing && (
        <ViewEditor
          project={project}
          initial={editing === "new" ? undefined : editing}
          canDelete={views.length > 1}
          close={() => setEditing(undefined)}
          saved={saved}
          refresh={refresh}
          expire={expire}
        />
      )}
    </>
  );
}

function ProjectLayout({
  view,
  archived,
  disabled,
  tasks,
  edit,
  changeTask,
  moveTask,
  refresh,
  filtered,
}: Pick<Props, "disabled" | "edit" | "changeTask" | "moveTask" | "refresh"> & {
  tasks: TaskDto[];
  view: ViewDto;
  archived: boolean;
  filtered: boolean;
}) {
  function open({ task }: Row) {
    if (!disabled && !archived) edit({ initial: task });
  }

  async function reschedule({ task, start, due }: Row) {
    const changes: PatchTaskRequest = {};
    if (start !== (task.start ?? "")) changes.start = start || null;
    if (due !== (task.end ?? "")) changes.end = due || null;
    if (!Object.keys(changes).length) return;
    const failed = await changeTask(task, changes);
    if (failed) edit(failed);
  }

  if (view.layout === "roadmap") {
    const rows = tasks.map(timelineRow);
    return (
      <Roadmap
        tasks={rows}
        allTasks={rows}
        disabled={archived}
        busy={disabled}
        open={open}
        dates={open}
        edit={reschedule}
      />
    );
  }
  const Layout = view.layout === "board" ? ProjectBoard : ProjectTable;
  return (
    <Layout
      view={view}
      tasks={tasks}
      edit={edit}
      moveTask={moveTask}
      changeTask={changeTask}
      refresh={refresh}
      archived={archived}
      disabled={disabled}
      filtered={filtered}
    />
  );
}
