import type {
  MemberDto,
  ProjectDto,
  RoadmapTaskDto,
  RoleDto,
  TaskDto,
  ViewDto,
} from "@milestones/contracts";
import { ApiError } from "@web/api/errors";
import { canEdit } from "@web/api/sharing";
import { BoardLimits } from "@web/planning/board-limits";
import type { PlanningWriteAccess } from "@web/planning/connection";
import type { TaskGroup } from "@web/planning/create";
import { CustomFields } from "@web/planning/custom-fields";
import type { BoardData, usePlanning, WipData } from "@web/planning/data";
import { DisplayMenu, DisplaySlot } from "@web/planning/display-menu";
import {
  type InlineAccess,
  InlineFieldEditor,
  type InlineFields,
  useInlineFields,
} from "@web/planning/inline-fields";
import { HostedIterationInsights } from "@web/planning/iteration-insights";
import { taskPriority, taskStatus } from "@web/planning/lists";
import {
  Assignees,
  isShared,
  type MemberNames,
  memberNames,
  peopleGroups,
} from "@web/planning/people";
import { CustomColumnBoard, ProjectBoard } from "@web/planning/project-board";
import { ProjectHistory } from "@web/planning/project-history";
import { ProjectTable, useTableGrouping } from "@web/planning/project-table";
import { TableSlice } from "@web/planning/table-slice";
import type { TaskEdit } from "@web/planning/task-editor";
import { TaskFilter } from "@web/planning/task-filter";
import { ViewEditor } from "@web/planning/view-editor";
import { viewLayouts } from "@web/planning/view-layout";
import { planningProjectUrl, planningViewUrl } from "@web/planning/view-path";
import { type TableSummary, ViewSummary } from "@web/planning/view-summary";
import { useViewValues, type ViewValues } from "@web/planning/view-values";
import { type DragPosition, usePointerDrag } from "@web/workspace/pointer-drag";
import { Roadmap } from "@web/workspace/roadmap";
import { Link2, Plus } from "lucide-react";
import { useState } from "react";
import { Navigate, NavLink, useNavigate } from "react-router-dom";

type Props = {
  owner: string;
  project: ProjectDto;
  role: RoleDto;
  members?: MemberDto[];
  tasks?: TaskDto[];
  board?: BoardData;
  wip?: WipData;
  saveLimits: ReturnType<typeof usePlanning>["saveLimits"];
  saveWidths: ReturnType<typeof usePlanning>["saveWidths"];
  roadmapTasks?: RoadmapTaskDto[];
  roadmapDependencies?: ReadonlyMap<string, string[]>;
  views: ViewDto[];
  viewId?: string;
  filter: string;
  override?: string;
  filterError?: ApiError;
  applyFilter: (query: string) => void;
  restoreFilter: () => void;
  saving: boolean;
  addTask: (group?: TaskGroup) => void;
  edit: (draft: TaskEdit) => void;
  editingView?: "new" | "fields" | ViewDto;
  editView: (view?: "new" | "fields" | ViewDto) => void;
  changeTask: ReturnType<typeof usePlanning>["changeTask"];
  changeTasks: ReturnType<typeof usePlanning>["changeTasks"];
  changeFieldValue: InlineAccess["changeFieldValue"];
  changeRoadmapDates: ReturnType<typeof usePlanning>["changeRoadmapDates"];
  moveTask: ReturnType<typeof usePlanning>["moveTask"];
  moveColumn: ReturnType<typeof usePlanning>["moveColumn"];
  disabled: boolean;
  writeAccess: PlanningWriteAccess;
  refresh: ReturnType<typeof usePlanning>["refresh"];
  expire: () => void;
};

function timelineRow(row: RoadmapTaskDto, view: ViewDto, dependencies?: string[]) {
  const { task } = row;
  return {
    id: task.id,
    title: task.title,
    status: taskStatus[task.status],
    start: row.start ?? "",
    due: row.end ?? "",
    dependencies,
    row,
    view,
  };
}

type Row = ReturnType<typeof timelineRow>;

function roadmapGrouping(names: MemberNames) {
  const people = peopleGroups(names);
  return [
    { field: "Status", labels: Object.values(taskStatus), of: (item: Row) => [item.status] },
    {
      field: "Priority",
      labels: Object.values(taskPriority).reverse(),
      of: (item: Row) => [taskPriority[item.row.task.priority]],
    },
    ...(names.size > 1 ? [{ ...people, of: (item: Row) => people.of(item.row.task) }] : []),
  ];
}

function rescheduledDates({ row, view, start, due }: Row) {
  const dates = { start: start || null, end: due || null };
  if (view.roadmapStartFieldId && view.roadmapStartFieldId === view.roadmapEndFieldId) {
    const moved = dates.start !== row.start ? dates.start : dates.end;
    return { start: moved, end: moved };
  }
  return dates;
}

export function ProjectViews({
  owner,
  project,
  role,
  members,
  tasks,
  board,
  wip,
  saveLimits,
  saveWidths,
  roadmapTasks,
  roadmapDependencies,
  views,
  viewId,
  filter,
  override,
  filterError,
  applyFilter,
  restoreFilter,
  saving,
  addTask,
  edit,
  editingView,
  editView,
  changeTask,
  changeTasks,
  changeFieldValue,
  changeRoadmapDates,
  moveTask,
  moveColumn,
  disabled,
  writeAccess,
  refresh,
  expire,
}: Props) {
  const navigate = useNavigate();
  const [slot, setSlot] = useState<HTMLElement | null>(null);
  const activeIndex = views.findIndex((item) => item.id === viewId);
  const view = views[activeIndex];
  const grouping = useTableGrouping(view?.tableGrouping);
  const configurable = role === "owner" && !project.archived;

  if (!viewId && views[0])
    return <Navigate to={planningViewUrl(project.id, views[0].id)} replace />;

  function saved(id?: string, filterChanged?: boolean) {
    editView();
    if (id === viewId && filterChanged) restoreFilter();
    else if (id === viewId) void refresh();
    else if (id) navigate(planningViewUrl(project.id, id));
    else navigate(planningProjectUrl(project.id), { replace: true });
  }

  function renderLayout(summary?: TableSummary) {
    if (!view || !tasks || filterError) return null;
    return (
      <ProjectLayout
        key={view.id}
        owner={owner}
        project={project}
        changeTasks={changeTasks}
        changeFieldValue={changeFieldValue}
        view={view}
        archived={project.archived || !canEdit(role)}
        readable={!project.archived}
        configurable={configurable}
        names={memberNames(members)}
        disabled={disabled}
        writeAccess={writeAccess}
        tasks={tasks}
        board={board}
        wip={wip}
        saveLimits={saveLimits}
        saveWidths={saveWidths}
        roadmapTasks={roadmapTasks}
        roadmapDependencies={roadmapDependencies}
        addTask={addTask}
        edit={edit}
        changeTask={changeTask}
        changeRoadmapDates={changeRoadmapDates}
        moveTask={moveTask}
        moveColumn={moveColumn}
        refresh={refresh}
        expire={expire}
        filter={override ?? filter}
        override={override}
        grouping={grouping}
        summary={summary}
      />
    );
  }

  return (
    <DisplaySlot.Provider value={slot}>
      <nav className="view-tabs" aria-label="Views">
        {views.map((item) => {
          const Icon = viewLayouts[item.layout].icon;
          return (
            <NavLink key={item.id} to={planningViewUrl(project.id, item.id)} end>
              <Icon size={14} aria-hidden /> {item.title}
            </NavLink>
          );
        })}
        {configurable && (
          <button type="button" disabled={disabled} onClick={() => editView("new")}>
            <Plus size={14} aria-hidden /> New View
          </button>
        )}
      </nav>
      {view && (
        <TaskFilter
          query={filter}
          error={filterError}
          apply={applyFilter}
          disabled={saving}
          members={members}
        >
          <DisplayMenu slot={setSlot}>
            {configurable && (
              <>
                <button
                  type="button"
                  className="control"
                  disabled={disabled}
                  onClick={() => editView(view)}
                >
                  Edit View
                </button>
                <button
                  type="button"
                  className="control"
                  disabled={disabled}
                  onClick={() => editView("fields")}
                >
                  Project Fields
                </button>
              </>
            )}
          </DisplayMenu>
        </TaskFilter>
      )}
      {view?.layout === "table" ? (
        <ViewSummary
          key={view.id}
          view={view}
          filter={override}
          rowGrouping={grouping.groupBy === "assignee" ? undefined : grouping.groupBy}
          ready={!disabled && tasks !== undefined && !filterError}
          expire={expire}
        >
          {(summary) => (
            <>
              <div className="table-with-slice">
                <TableSlice disabled={saving} members={members} />
                <div className="table-with-slice-content">{renderLayout(summary)}</div>
              </div>
              <ProjectHistory
                key={project.id}
                project={project.id}
                owner={owner}
                ready={!disabled}
                expire={expire}
              />
              <HostedIterationInsights
                key={JSON.stringify([view.id, view.revision, override])}
                view={view}
                filter={override}
                ready={!disabled && tasks !== undefined && !filterError}
                expire={expire}
              />
            </>
          )}
        </ViewSummary>
      ) : (
        renderLayout()
      )}
      {!view && (
        <p className="empty">{viewId ? "This view could not be found." : "No saved views."}</p>
      )}
      {editingView === "fields" && (
        <CustomFields
          key={project.id}
          project={project}
          close={() => editView()}
          writeAccess={writeAccess}
          refresh={refresh}
          expire={expire}
        />
      )}
      {editingView && editingView !== "fields" && (
        <ViewEditor
          project={project}
          initial={editingView === "new" ? undefined : editingView}
          shared={isShared(members)}
          canDelete={views.length > 1}
          canMoveEarlier={activeIndex > 0}
          canMoveLater={activeIndex >= 0 && activeIndex < views.length - 1}
          writeAccess={writeAccess}
          close={() => editView()}
          saved={saved}
          refresh={refresh}
          expire={expire}
        />
      )}
    </DisplaySlot.Provider>
  );
}

type LayoutProps = Pick<
  Props,
  | "owner"
  | "project"
  | "disabled"
  | "writeAccess"
  | "addTask"
  | "edit"
  | "changeTask"
  | "changeTasks"
  | "changeFieldValue"
  | "changeRoadmapDates"
  | "moveTask"
  | "moveColumn"
  | "board"
  | "wip"
  | "saveLimits"
  | "saveWidths"
  | "refresh"
  | "expire"
  | "roadmapTasks"
  | "roadmapDependencies"
  | "override"
> & {
  tasks: TaskDto[];
  view: ViewDto;
  /** Nothing here can change: the project is archived, or this account only views it. */
  archived: boolean;
  /** Tasks open, if only to read them. */
  readable: boolean;
  /** Its owner changes the view, its limits and its widths. */
  configurable: boolean;
  names: MemberNames;
  filter: string;
  grouping: ReturnType<typeof useTableGrouping>;
  summary?: TableSummary;
};

function ProjectLayout(props: LayoutProps) {
  const {
    owner,
    project,
    view,
    archived,
    readable,
    configurable,
    names,
    disabled,
    writeAccess,
    tasks,
    board,
    roadmapTasks,
    roadmapDependencies,
    edit,
    changeTask,
    changeTasks,
    changeFieldValue,
    changeRoadmapDates,
    moveTask,
    refresh,
    expire,
    filter,
    override,
  } = props;
  const filtered = Boolean(filter);
  const projection = useViewValues({
    view,
    tasks,
    owner,
    filter: override,
    board: board === "unsupported" ? undefined : board,
    ready: !disabled && board !== "unsupported",
    expire,
  });
  const inline = useInlineFields({
    view,
    tasks,
    archived,
    disabled,
    writeAccess,
    changeFieldValue,
    refresh,
    expire,
  });
  const detached = inline.session && (!inline.current || view.layout === "roadmap") && (
    <InlineFieldEditor editor={inline} />
  );
  const [predecessorTarget, setPredecessorTarget] = useState<string>();
  const [undoDates, setUndoDates] = useState<{
    task: TaskDto;
    view: ViewDto;
    previous: Pick<RoadmapTaskDto, "start" | "end">;
  }>();
  const [scheduleNotice, setScheduleNotice] = useState("");
  const { handlers: dependencyDrag } = usePointerDrag<Row>({
    preview(task, point) {
      setPredecessorTarget(predecessorAt(task, point));
    },
    drop(task, point) {
      if (disabled || archived || !writeAccess.canWrite()) return;
      const predecessorId = predecessorAt(task, point);
      if (predecessorId) edit({ initial: task.row.task, dependencies: "dialog", predecessorId });
    },
    clear: () => setPredecessorTarget(undefined),
  });

  function predecessorAt(task: Row, { x, y }: DragPosition) {
    const bar = document.elementFromPoint(x, y)?.closest<HTMLElement>("[data-timeline-task]");
    const id = bar?.dataset.timelineTask;
    if (!id || id === task.id || task.dependencies?.includes(id)) return;
    if (roadmapTasks?.some(({ task }) => task.id === id && task.parentTaskId === null)) return id;
  }

  function open({ row }: Row) {
    if (!disabled && readable) edit({ initial: row.task });
  }

  function readLabel(item: Row) {
    return (
      <div className="timeline-task-label">
        <button type="button" className="task-name" disabled={disabled} onClick={() => open(item)}>
          {item.title}
        </button>
        <Assignees task={item.row.task} names={names} />
      </div>
    );
  }

  function rowAction(task: Row) {
    const predecessors = predecessorAction(task);
    if (!predecessors && !task.row.task.assignees.length) return null;
    return (
      <>
        <Assignees task={task.row.task} names={names} />
        {predecessors}
      </>
    );
  }

  function predecessorAction(task: Row) {
    const { row } = task;
    if (!configurable || row.task.parentTaskId !== null) return null;
    return (
      <button
        type="button"
        className="icon-button timeline-task-action"
        disabled={disabled}
        aria-label={`Edit predecessors for ${row.task.title}`}
        title="Click to edit predecessors or drag onto a predecessor bar"
        {...dependencyDrag(task, false)}
        onClick={() => {
          if (writeAccess.canWrite()) edit({ initial: row.task, dependencies: "dialog" });
        }}
      >
        <Link2 size={15} aria-hidden />
      </button>
    );
  }

  function openDates({ row, view }: Row) {
    if (!disabled && !archived)
      edit({ initial: row.task, roadmap: { view, dates: { start: row.start, end: row.end } } });
  }

  async function reschedule(item: Row) {
    const { row, view } = item;
    const dates = rescheduledDates(item);
    const changes = {
      ...(dates.start !== row.start && { start: dates.start }),
      ...(dates.end !== row.end && { end: dates.end }),
    };
    if (!Object.keys(changes).length) return;
    setScheduleNotice("");
    const result = await changeRoadmapDates(view, row.task, dates);
    if (!result) return;
    if ("error" in result) {
      edit({
        initial: row.task,
        roadmap: { view, dates: { start: row.start, end: row.end } },
        failure: { changes, error: result.error },
      });
      return;
    }
    const { saved } = result;
    if (saved.taskRevision !== row.task.revision) {
      setUndoDates({
        view,
        task: { ...row.task, revision: saved.taskRevision },
        previous: { start: row.start, end: row.end },
      });
    }
  }

  async function undoSchedule() {
    if (!undoDates || disabled || archived || !writeAccess.canWrite()) return;
    const { task, previous, view: baseline } = undoDates;
    setUndoDates(undefined);
    if (view.revision !== baseline.revision || view.id !== baseline.id) {
      setScheduleNotice("The saved view changed. Review its current dates.");
      return;
    }
    const result = await changeRoadmapDates(baseline, task, previous);
    if (result && "saved" in result) {
      setScheduleNotice("Previous dates restored.");
      return;
    }
    const error = result && "error" in result ? result.error : undefined;
    setScheduleNotice(
      error instanceof ApiError && [409, 412].includes(error.status)
        ? "The task or view changed. Review the current dates."
        : "Couldn’t confirm undo. Check the current dates."
    );
    void refresh();
  }

  function scheduleAction() {
    if (undoDates?.view.id === view.id && !archived)
      return (
        <button
          type="button"
          className="control"
          disabled={disabled}
          onClick={() => void undoSchedule()}
        >
          Undo Schedule Change
        </button>
      );
    if (scheduleNotice) return <span role="status">{scheduleNotice}</span>;
  }

  if (filtered && !tasks.length && view.layout === "roadmap") {
    return (
      <>
        {detached}
        <p className="empty">No tasks match this filter.</p>
        {scheduleAction()}
      </>
    );
  }
  if (view.layout === "roadmap") {
    const rows = (roadmapTasks ?? []).map((row) =>
      timelineRow(row, view, roadmapDependencies?.get(row.task.id))
    );
    return (
      <>
        {detached}
        <Roadmap
          project={project}
          printTitle={view.title}
          tasks={rows}
          allTasks={rows}
          grouping={roadmapGrouping(names)}
          disabled={archived}
          busy={disabled}
          open={open}
          label={archived && readable ? readLabel : undefined}
          rowAction={archived ? undefined : rowAction}
          predecessorTarget={predecessorTarget}
          scheduleAction={scheduleAction()}
          dates={openDates}
          edit={reschedule}
        />
      </>
    );
  }
  if (view.layout === "board") {
    return (
      <>
        {detached}
        <BoardLayout {...props} inline={inline} projection={projection} />
      </>
    );
  }
  return (
    <>
      {detached}
      <ValuesNotice failed={projection.failed} refresh={refresh} />
      <ProjectTable
        key={JSON.stringify([archived, filter])}
        owner={owner}
        expire={expire}
        writeAccess={writeAccess}
        changeTasks={changeTasks}
        view={view}
        tasks={tasks}
        addTask={props.addTask}
        saveWidths={props.saveWidths}
        edit={edit}
        moveTask={moveTask}
        changeTask={changeTask}
        refresh={refresh}
        inline={inline}
        projection={projection}
        archived={archived}
        readable={readable}
        configurable={configurable}
        names={names}
        disabled={disabled}
        filtered={filtered}
        grouping={props.grouping}
        summary={props.summary}
      />
    </>
  );
}

function BoardLayout({
  view,
  tasks,
  board,
  wip,
  saveLimits,
  filter,
  archived,
  readable,
  configurable,
  names,
  disabled,
  writeAccess,
  edit,
  moveColumn,
  moveTask,
  changeTask,
  refresh,
  inline,
  projection,
}: Pick<
  LayoutProps,
  | "view"
  | "tasks"
  | "board"
  | "wip"
  | "saveLimits"
  | "filter"
  | "archived"
  | "readable"
  | "configurable"
  | "names"
  | "disabled"
  | "writeAccess"
  | "edit"
  | "moveColumn"
  | "moveTask"
  | "changeTask"
  | "refresh"
> & { inline: InlineFields; projection: ViewValues }) {
  const filtered = Boolean(filter);
  const custom = view.boardColumnFieldId ? board : undefined;
  if (custom === "unsupported")
    return <p className="empty">This Board’s column field is unavailable here.</p>;
  if (view.boardColumnFieldId && custom?.fieldId !== view.boardColumnFieldId) return null;
  return (
    <>
      <ValuesNotice failed={projection.failed} refresh={refresh} />
      <BoardLimits
        key={filter}
        view={view}
        board={custom}
        wip={wip}
        saveLimits={saveLimits}
        archived={!configurable}
        disabled={disabled}
        availability={writeAccess.availability}
        refresh={refresh}
      >
        {(laneLimit) =>
          custom ? (
            <CustomColumnBoard
              view={view}
              board={custom}
              archived={archived}
              readable={readable}
              names={names}
              disabled={disabled}
              edit={edit}
              moveColumn={moveColumn}
              refresh={refresh}
              filtered={filtered}
              laneLimit={laneLimit}
              inline={inline}
              projection={projection}
            />
          ) : (
            <ProjectBoard
              view={view}
              tasks={tasks}
              edit={edit}
              moveTask={moveTask}
              changeTask={changeTask}
              refresh={refresh}
              archived={archived}
              readable={readable}
              names={names}
              disabled={disabled}
              filtered={filtered}
              laneLimit={laneLimit}
              inline={inline}
              projection={projection}
            />
          )
        }
      </BoardLimits>
    </>
  );
}

function ValuesNotice({ failed, refresh }: { failed?: boolean; refresh: Props["refresh"] }) {
  if (!failed) return null;
  return (
    <div className="empty" role="alert">
      Couldn’t load visible fields.
      <button className="control" type="button" onClick={refresh}>
        Refresh View
      </button>
    </div>
  );
}
