import type {
  BoardTasksDto,
  FieldDto,
  FieldValueDto,
  GoalDto,
  ListResponse,
  MemberDto,
  MoveBoardTaskRequest,
  MoveTaskRequest,
  PatchTaskRequest,
  ProjectDto,
  ReplaceWipLimitsRequest,
  RoadmapTaskDto,
  SharedGoalDto,
  TaskDto,
  ViewDto,
  WipLaneDto,
  WipStatusDto,
} from "@milestones/contracts";
import { ApiError } from "@web/api/errors";
import { setFieldValue } from "@web/api/fields";
import {
  listBoardTasks,
  listDependencies,
  listFields,
  listGoals,
  listIterations,
  listPlanningTasks,
  listProjectProgress,
  listProjects,
  listProjectTaskDependencies,
  listRoadmapTasks,
  listSubtasks,
  listTasks,
  listViews,
  listViewTasks,
  listWipLimits,
  type MissingWipLimit,
  moveViewColumn,
  moveViewTask,
  OwnerMismatch,
  PlanningDataError,
  patchTask,
  patchTasks,
  patchView,
  removeUnavailableWipLimit,
  replaceWipLimits,
  setRoadmapTaskDates,
  type TaskSelection,
} from "@web/api/planning";
import { canEdit, type HiddenShare, listMembers, readShared, sessionEnded } from "@web/api/sharing";
import type { usePlanningChanges } from "@web/planning/changes";
import { useCallback, useEffect, useEffectEvent, useRef, useState } from "react";

type ReadPage<T> = (
  page: { limit: number; offset: number },
  signal: AbortSignal
) => Promise<ListResponse<T> & { omitted?: number }>;

export type ComparisonScope = { mode: "tasks" | "projects"; selection: TaskSelection };
export type BoardColumns = Pick<BoardTasksDto, "fieldId" | "fieldRevision" | "items"> & {
  type: BoardTasksDto["source"]["type"];
  columns: { id: string; name: string }[];
};
export type BoardData = BoardColumns | "unsupported";
export type WipData = ReadonlyMap<string, WipStatusDto> | "unavailable";

/** What others share with this account, by goal or project ID. Everything else is its own. */
export type SharedAccess = ReadonlyMap<string, Pick<SharedGoalDto, "owner" | "role">>;

type PlanningData = {
  omitted: number;
  hidden: HiddenShare[];
  sharedStatus: "loading" | "unavailable" | "ready";
  goals: GoalDto[];
  projects: ProjectDto[];
  shared: SharedAccess;
  /** Everyone in the project or the compared tasks on screen. */
  members?: MemberDto[];
  selectedProjects?: ProjectDto[];
  tasks: TaskDto[];
  views: ViewDto[];
  comparison?: ComparisonScope;
  override?: string;
  slice?: string;
  taskOverride?: string;
  project?: ProjectDto;
  view?: ViewDto;
  board?: BoardData;
  wip?: WipData;
  roadmapTasks?: RoadmapTaskDto[];
  roadmapDependencies?: ReadonlyMap<string, string[]>;
  filterError?: ApiError;
};

export function wipLaneKey(lane: WipLaneDto) {
  switch (lane.kind) {
    case "status":
      return lane.status;
    case "unassigned":
      return lane.kind;
    default:
      return lane.id;
  }
}

export function missingWipLimits(board: BoardData | undefined, limits: WipData | undefined) {
  if (
    !board ||
    board === "unsupported" ||
    board.type !== "singleSelect" ||
    !limits ||
    limits === "unavailable"
  )
    return [];
  const available = new Set(board.columns.map(({ id }) => id));
  return [...limits.values()].flatMap(({ lane, maxItems }) =>
    lane.kind === "singleSelect" && !available.has(lane.id) ? [{ id: lane.id, maxItems }] : []
  );
}

// Offset pagination can skip or repeat rows if another client changes the list.
export async function collect<T extends { id: string }>(
  read: ReadPage<T>,
  signal: AbortSignal,
  skipped?: (count: number) => void
) {
  const rows = new Map<string, T>();
  let total: number | undefined;
  let offset = 0;
  do {
    const page = await read({ limit: 100, offset }, signal);
    total ??= page.total;
    const received = page.items.length + (page.omitted ?? 0);
    if (
      page.total !== total ||
      received > 100 ||
      offset + received > total ||
      (!received && offset < total)
    )
      throw new PlanningDataError();
    for (const item of page.items) {
      if (rows.has(item.id)) throw new PlanningDataError();
      rows.set(item.id, item);
    }
    offset += received;
  } while (offset < total);
  skipped?.(offset - rows.size);
  return [...rows.values()];
}

export function readDependencies(owner: string, signal: AbortSignal) {
  return collect((page, request) => listDependencies(page, owner, request), signal);
}

export async function readProgress(owner: string, signal: AbortSignal) {
  const rows = await collect((page, request) => listProjectProgress(page, owner, request), signal);
  return new Map(rows.map((row) => [row.id, row]));
}

export async function readSubtasks(parent: TaskDto, signal: AbortSignal, owner?: string) {
  const tasks = await collect((page, signal) => listSubtasks(parent, page, signal, owner), signal);
  if (
    tasks.some(
      (task) =>
        task.projectId !== parent.projectId ||
        task.parentTaskId !== parent.id ||
        task.id === parent.id
    )
  )
    throw new PlanningDataError();
  return tasks;
}

export async function readTaskDependencies(task: TaskDto, signal: AbortSignal) {
  const [tasks, edges] = await Promise.all([
    collect((page, signal) => listTasks(task.projectId, page, signal), signal),
    collect((page, signal) => listProjectTaskDependencies(task.projectId, page, signal), signal),
  ]);
  if (
    tasks.some(
      ({ projectId, parentTaskId }) => projectId !== task.projectId || parentTaskId !== null
    ) ||
    edges.some(({ blocker, blocked }) => blocker.kind !== "task" || blocked.kind !== "task")
  )
    throw new PlanningDataError();
  return {
    tasks: tasks.filter(({ id }) => id !== task.id),
    edges: edges.filter(({ blocked }) => blocked.id === task.id),
  };
}

export async function readProjectFields(projectId: string, signal: AbortSignal) {
  const fields = await collect((page, signal) => listFields(projectId, page, signal), signal);
  if (fields.some((field) => field.projectId !== projectId)) throw new PlanningDataError();
  return fields;
}

export async function readNumberFields(projectId: string, signal: AbortSignal) {
  return (await readProjectFields(projectId, signal)).filter((field) => field.type === "number");
}

export function roleIn(shared: SharedAccess | undefined, id: string) {
  return shared?.get(id)?.role ?? "owner";
}

async function readOwned(owner: string, signal: AbortSignal) {
  function checkOwner(value: string | null) {
    if (value !== null && value !== owner) throw new OwnerMismatch();
  }
  let omitted = 0;
  function skipped(count: number) {
    omitted += count;
  }
  const [goals, active, archived] = await Promise.all([
    collect((page, signal) => listGoals(page, signal, checkOwner), signal, skipped),
    collect((page, signal) => listProjects(page, signal, checkOwner), signal, skipped),
    collect(
      (page, signal) => listProjects({ ...page, archived: true }, signal, checkOwner),
      signal,
      skipped
    ),
  ]);
  const projects = [...active, ...archived];
  if (new Set(projects.map((item) => item.id)).size !== projects.length)
    throw new PlanningDataError();
  return { goals, projects, omitted };
}

type Owned = Awaited<ReturnType<typeof readOwned>>;
type Shared = Awaited<ReturnType<typeof readShared>>;

function distinctShares(own: Owned, shared: Shared) {
  // A repeated identity must never replace a private role or pick a role by row order.
  const seen = new Set([...own.goals, ...own.projects].map(({ id }) => id));
  const ambiguous = new Set<string>();
  function remember(id: string) {
    if (seen.has(id)) ambiguous.add(id);
    seen.add(id);
  }
  for (const { goal } of shared.goals) remember(goal.id);
  for (const { project } of shared.projects) remember(project.id);
  for (const { id } of shared.hidden) remember(id);
  const goals = shared.goals.filter(({ goal }) => !ambiguous.has(goal.id));
  const projects = shared.projects.filter(({ project }) => !ambiguous.has(project.id));
  const omitted =
    shared.omitted +
    (shared.goals.length - goals.length) +
    (shared.projects.length - projects.length);
  const hidden = shared.hidden.filter(({ id }) => !ambiguous.has(id));
  return { goals, projects, omitted, hidden };
}

function directoryWith(own: Owned, shared: Shared | null | undefined) {
  const valid = shared
    ? distinctShares(own, shared)
    : { goals: [], projects: [], hidden: [], omitted: 0 };
  const { goals, projects, hidden } = valid;
  const omitted = own.omitted + valid.omitted;
  const visible = new Set(goals.map(({ goal }) => goal.id));
  const sharedStatus: PlanningData["sharedStatus"] =
    shared === null ? "loading" : shared ? "ready" : "unavailable";
  return {
    goals: [...own.goals, ...goals.map(({ goal }) => goal)],
    projects: [
      ...own.projects,
      // Someone may share a project without the goal it belongs to.
      ...projects.map(({ project }) =>
        project.goalId && !visible.has(project.goalId) ? { ...project, goalId: null } : project
      ),
    ],
    shared: new Map([
      ...goals.map(({ goal, owner, role }) => [goal.id, { owner, role }] as const),
      ...projects.map(({ project, owner, role }) => [project.id, { owner, role }] as const),
    ]),
    sharedStatus,
    omitted,
    hidden,
  };
}

async function readDirectory(
  owner: string,
  signal: AbortSignal,
  projectId: string | undefined,
  goalId: string | undefined,
  comparing: boolean,
  expire: () => void
) {
  const listing = readShared({ owner, signal }).catch((error: unknown) => {
    if (
      sessionEnded(error) ||
      error instanceof OwnerMismatch ||
      (error instanceof ApiError && error.status === 412)
    )
      expire();
    return undefined;
  });
  const own = await readOwned(owner, signal);
  // A shared deep link or comparison needs its access list before reading details.
  // Home and private items can open while that request is still in flight.
  const needsShared =
    comparing ||
    (projectId && !own.projects.some(({ id }) => id === projectId)) ||
    (goalId && !own.goals.some(({ id }) => id === goalId));
  const shared = needsShared ? await listing : await Promise.race([listing, Promise.resolve(null)]);
  return {
    directory: directoryWith(own, shared),
    remaining: shared === null ? listing.then((result) => directoryWith(own, result)) : undefined,
  };
}

async function load(
  directory: ReturnType<typeof directoryWith>,
  owner: string,
  projectId: string | undefined,
  viewId: string | undefined,
  override: string | undefined,
  slice: string | undefined,
  signal: AbortSignal,
  comparison: ComparisonScope | undefined
): Promise<PlanningData> {
  const { projects } = directory;
  if (comparison?.mode === "projects") {
    const selected = new Set(comparison.selection.goalIds);
    const selectedProjects = projects.filter(
      ({ archived, goalId }) => !archived && goalId && selected.has(goalId)
    );
    return { ...directory, selectedProjects, tasks: [], views: [], comparison, override, slice };
  }
  if (comparison) {
    const selection =
      directory.sharedStatus === "unavailable" || directory.omitted
        ? {
            goalIds: comparison.selection.goalIds.filter((id) =>
              directory.goals.some((goal) => goal.id === id)
            ),
            projectIds: comparison.selection.projectIds.filter((id) =>
              projects.some((project) => project.id === id)
            ),
          }
        : comparison.selection;
    const tasks = await compareTasks(selection, projects, signal);
    const members = await compareMembers(selection, directory, tasks, { owner, signal });
    return { ...directory, tasks, members, views: [], comparison, override, slice };
  }
  const project = projects.find((item) => item.id === projectId);
  const [views, members] = project
    ? await Promise.all([
        collect((page, signal) => listViews(project.id, page, signal), signal),
        listMembers({ kind: "project", id: project.id }, { owner, signal }),
      ])
    : [[]];
  if (views.some((view) => view.projectId !== projectId)) throw new PlanningDataError();
  const view = views.find((item) => item.id === viewId);
  const taskOverride =
    view?.layout === "table" && slice
      ? [override ?? view.filter, slice].filter(Boolean).join(" ")
      : override;
  const { tasks, board, roadmapTasks, roadmapDependencies, filterError } = view
    ? await loadTasks(view, taskOverride, signal)
    : { tasks: [] };
  if (tasks.some((task) => task.projectId !== projectId || task.parentTaskId !== null))
    throw new PlanningDataError();
  const wip =
    view?.layout === "board" && !filterError && board !== "unsupported"
      ? await readWip(view, board, override, signal)
      : undefined;
  return {
    ...directory,
    members,
    project,
    tasks,
    board,
    wip,
    roadmapTasks,
    roadmapDependencies,
    views,
    view,
    override,
    slice,
    taskOverride,
    filterError,
    comparison,
  };
}

async function compareTasks(
  selection: TaskSelection,
  available: ProjectDto[],
  signal: AbortSignal
) {
  if (!selection.projectIds.length && !selection.goalIds.length) return [];
  const projects = new Set(selection.projectIds);
  const goals = new Set(selection.goalIds);
  const scope = new Set(
    available
      .filter(
        (item) =>
          !item.archived && (projects.has(item.id) || (item.goalId && goals.has(item.goalId)))
      )
      .map((item) => item.id)
  );
  const tasks = await collect((page, signal) => listPlanningTasks(selection, page, signal), signal);
  const parents = new Map(
    tasks.filter((task) => task.parentTaskId === null).map((task) => [task.id, task.projectId])
  );
  if (
    tasks.some(
      (task) =>
        !scope.has(task.projectId) ||
        (task.parentTaskId !== null && parents.get(task.parentTaskId) !== task.projectId)
    )
  )
    throw new PlanningDataError();
  return tasks;
}

async function compareMembers(
  { goalIds, projectIds }: TaskSelection,
  { goals, projects }: Pick<PlanningData, "goals" | "projects">,
  tasks: TaskDto[],
  access: { owner: string; signal: AbortSignal }
) {
  const known = new Set([...goals, ...projects].map(({ id }) => id));
  const lists = await Promise.all([
    ...goalIds.filter((id) => known.has(id)).map((id) => listMembers({ kind: "goal", id }, access)),
    ...projectIds
      .filter((id) => known.has(id))
      .map((id) => listMembers({ kind: "project", id }, access)),
  ]);
  const members = new Map<string, MemberDto>();
  function add(list: MemberDto[]) {
    for (const member of list) if (member.joined) members.set(member.id, member);
  }
  lists.forEach(add);
  // Someone in a project without its goal is only found through that project.
  const read = new Set(projectIds);
  for (const { projectId, assignees } of tasks) {
    if (read.has(projectId) || assignees.every((id) => members.has(id))) continue;
    read.add(projectId);
    add(await listMembers({ kind: "project", id: projectId }, access));
  }
  return [...members.values()];
}

async function loadTasks(
  view: ViewDto,
  override: string | undefined,
  signal: AbortSignal
): Promise<{
  tasks: TaskDto[];
  board?: BoardData;
  roadmapTasks?: RoadmapTaskDto[];
  roadmapDependencies?: Map<string, string[]>;
  filterError?: ApiError;
}> {
  try {
    if (view.layout === "board" && view.boardColumnFieldId) {
      const board = await readBoard(view, override, signal);
      return { tasks: board.items.map(({ task }) => task), board };
    }
    if (view.layout === "roadmap") {
      const roadmapTasks = await collect(async (page, signal) => {
        const result = await listRoadmapTasks(view, { ...page, filter: override }, signal);
        return { ...result, items: result.items.map((row) => ({ ...row, id: row.task.id })) };
      }, signal);
      const tasks = roadmapTasks.map(({ task }) => task);
      const roadmapDependencies =
        tasks.length > 1 ? await readRoadmapDependencies(view.projectId, tasks, signal) : undefined;
      return { roadmapTasks, tasks, roadmapDependencies };
    }
    return {
      tasks: await collect(
        (page, signal) => listViewTasks(view, { ...page, filter: override }, signal),
        signal
      ),
    };
  } catch (error) {
    if (
      error instanceof ApiError &&
      error.status === 422 &&
      error.code === "CUSTOM_BOARD_REQUIRED" &&
      view.boardColumnFieldId
    )
      return { tasks: [], board: "unsupported" };
    if (
      (override ?? view.filter) &&
      error instanceof ApiError &&
      error.status === 400 &&
      error.code === "VALIDATION_ERROR" &&
      error.field === "filter"
    )
      return { tasks: [], filterError: error };
    throw error;
  }
}

export function sameWipConfig(
  view: ViewDto,
  limits: ReadonlyMap<string, WipStatusDto>,
  currentView: ViewDto | undefined,
  current: WipData | undefined
) {
  if (
    view.id !== currentView?.id ||
    view.projectId !== currentView.projectId ||
    view.revision !== currentView.revision ||
    view.boardColumnFieldId !== currentView.boardColumnFieldId ||
    !current ||
    current === "unavailable" ||
    limits.size !== current.size
  )
    return false;
  for (const [key, { maxItems, lane }] of limits) {
    const item = current.get(key);
    if (item?.maxItems !== maxItems || item.lane.kind !== lane.kind) return false;
  }
  return true;
}

async function readWip(
  view: ViewDto,
  board: BoardColumns | undefined,
  filter: string | undefined,
  signal: AbortSignal
): Promise<WipData> {
  try {
    const budget = AbortSignal.any([signal, AbortSignal.timeout(5000)]);
    const items = await listWipLimits(view, filter, budget);
    const columns = new Set(board?.columns.map(({ id }) => id));
    const limits = new Map<string, WipStatusDto>();
    for (const item of items) {
      const { lane } = item;
      const key = wipLaneKey(lane);
      const valid = board
        ? lane.kind === "unassigned" ||
          (lane.kind === board.type && (board.type === "singleSelect" || columns.has(lane.id)))
        : lane.kind === "status";
      if (!valid || limits.has(key)) throw new PlanningDataError();
      limits.set(key, item);
    }
    return limits;
  } catch (error) {
    const reason = signal.reason;
    if (
      unauthorized(error) ||
      (signal.aborted && !(reason instanceof DOMException && reason.name === "TimeoutError"))
    )
      throw error;
    return "unavailable";
  }
}

async function readBoard(
  view: ViewDto,
  override: string | undefined,
  signal: AbortSignal
): Promise<BoardColumns> {
  let first: BoardTasksDto | undefined;
  const items = await collect(async (page, signal) => {
    const result = await listBoardTasks(view, { ...page, filter: override }, signal);
    first ??= result;
    if (
      result.fieldRevision !== first.fieldRevision ||
      !sameBoardSource(result.source, first.source)
    )
      throw new PlanningDataError();
    return { total: result.total, items: result.items.map((row) => ({ ...row, id: row.task.id })) };
  }, signal);
  if (!first) throw new PlanningDataError();
  const { fieldId, fieldRevision, source } = first;
  const columns =
    source.type === "singleSelect"
      ? source.options
      : await readBoardCalendar(view.projectId, { fieldId, fieldRevision }, signal);
  const ids = new Set(columns.map(({ id }) => id));
  if (items.some(({ columnId }) => columnId !== null && !ids.has(columnId)))
    throw new PlanningDataError();
  return { fieldId, fieldRevision, type: source.type, columns, items };
}

function sameBoardSource(left: BoardTasksDto["source"], right: BoardTasksDto["source"]) {
  if (left.type === "iteration" || right.type === "iteration") return left.type === right.type;
  return (
    left.options.length === right.options.length &&
    left.options.every(({ id }, index) => id === right.options[index].id)
  );
}

export async function readCalendar(
  projectId: string,
  field: Pick<BoardTasksDto, "fieldId" | "fieldRevision">,
  signal: AbortSignal
) {
  const calendar = await collect(
    (page, signal) => listIterations(projectId, field, page, signal),
    signal
  );
  for (const [index, cycle] of calendar.entries()) {
    if (
      cycle.ordinal !== index + 1 ||
      (index > 0 && cycle.firstDate <= calendar[index - 1].lastDate)
    )
      throw new PlanningDataError();
  }
  return calendar;
}

async function readBoardCalendar(
  projectId: string,
  field: Pick<BoardTasksDto, "fieldId" | "fieldRevision">,
  signal: AbortSignal
) {
  const calendar = await readCalendar(projectId, field, signal);
  return calendar.map(({ id, ordinal, name }) => ({ id, name: name ?? `Iteration ${ordinal}` }));
}

async function readRoadmapDependencies(projectId: string, tasks: TaskDto[], signal: AbortSignal) {
  const visible = new Set(tasks.map(({ id }) => id));
  const edges = await collect(
    (page, signal) => listProjectTaskDependencies(projectId, page, signal),
    signal
  );
  const blockers = new Map<string, string[]>();
  for (const { blocker, blocked } of edges) {
    if (blocker.kind !== "task" || blocked.kind !== "task") throw new PlanningDataError();
    if (!visible.has(blocker.id) || !visible.has(blocked.id)) continue;
    const incoming = blockers.get(blocked.id) ?? [];
    incoming.push(blocker.id);
    blockers.set(blocked.id, incoming);
  }
  return blockers;
}

export function unauthorized(error: unknown) {
  return error instanceof ApiError && [401, 403].includes(error.status);
}

export type PlanningConnection = { phase: "verified" | "offline" | "checking" };

type Connectivity = {
  owner: string;
  connection: PlanningConnection;
  getConnection: () => PlanningConnection;
  changes: ReturnType<typeof usePlanningChanges>;
};

export function usePlanning(
  goalId: string | undefined,
  projectId: string | undefined,
  viewId: string | undefined,
  override: string | undefined,
  slice: string | undefined,
  recheck: () => void,
  comparison: ComparisonScope | undefined,
  pauseLiveRefresh: boolean,
  { owner, connection, getConnection, changes: { generation, latest: received } }: Connectivity
) {
  const [data, setData] = useState<PlanningData>();
  const currentData = data?.override === override && data?.slice === slice ? data : undefined;
  const [status, setStatus] = useState<"loading" | "ready" | "saving" | "failed">("loading");
  const [failedReads, setFailedReads] = useState(0);
  const latest = useRef<{ request: AbortController; loading: boolean } | null>(null);
  const writing = useRef<AbortController | null>(null);
  const previousConnection = useRef(connection);
  const loadedConnection = useRef<PlanningConnection | undefined>(undefined);
  const covered = useRef(generation);

  const expire = useCallback(() => {
    latest.current?.request.abort();
    covered.current = received.current;
    setFailedReads(0);
    loadedConnection.current = undefined;
    setData(undefined);
    setStatus("failed");
    recheck();
  }, [recheck, received]);

  const failedRead = useCallback(
    (error: unknown, request: AbortController, verified: PlanningConnection) => {
      if (request.signal.aborted) return;
      request.abort();
      if (unauthorized(error) || error instanceof OwnerMismatch) return expire();
      if (getConnection() !== verified) return;
      const needsRetry = received.current > covered.current;
      setFailedReads((count) => (needsRetry ? count + 1 : 0));
      setStatus("failed");
    },
    [expire, getConnection, received]
  );

  const refresh = useCallback(async () => {
    const verified = getConnection();
    if (verified.phase !== "verified" || writing.current) return;
    latest.current?.request.abort();
    const request = new AbortController();
    latest.current = { request, loading: true };
    const generation = received.current;
    setStatus("loading");

    try {
      // Bound the entire paginated refresh, even if each page is individually fast.
      const signal = AbortSignal.any([request.signal, AbortSignal.timeout(60000)]);
      const { directory, remaining } = await readDirectory(
        owner,
        signal,
        projectId,
        goalId,
        Boolean(comparison),
        () => {
          if (!request.signal.aborted && getConnection() === verified) expire();
        }
      );
      const next = await load(
        directory,
        owner,
        projectId,
        viewId,
        override,
        slice,
        signal,
        comparison
      );
      if (request.signal.aborted || getConnection() !== verified) return;
      loadedConnection.current = verified;
      covered.current = generation;
      setFailedReads(0);
      setData(next);
      if (remaining) {
        void remaining.then((complete) => {
          if (request.signal.aborted || getConnection() !== verified) return;
          setData({ ...next, ...complete });
        });
      }
      setStatus("ready");
      return next;
    } catch (error) {
      failedRead(error, request, verified);
    } finally {
      if (latest.current?.request === request) latest.current.loading = false;
    }
  }, [
    owner,
    goalId,
    projectId,
    viewId,
    override,
    slice,
    comparison,
    expire,
    failedRead,
    getConnection,
    received,
  ]);

  const invalidated = generation > covered.current;
  useEffect(() => {
    void refresh();
    return () => {
      latest.current?.request.abort();
      writing.current?.abort();
    };
  }, [refresh]);

  useEffect(() => {
    const changed = previousConnection.current !== connection;
    previousConnection.current = connection;
    if (changed && connection.phase === "verified") void refresh();
  }, [connection, refresh]);

  const retryLive = useEffectEvent(() => {
    if (
      !document.hidden &&
      !pauseLiveRefresh &&
      !latest.current?.loading &&
      !writing.current &&
      received.current > covered.current
    )
      void refresh();
  });

  useEffect(() => {
    if (
      connection.phase !== "verified" ||
      !invalidated ||
      pauseLiveRefresh ||
      status === "loading" ||
      status === "saving"
    )
      return;
    const delay = failedReads ? Math.min(30_000, 1000 * 2 ** (failedReads - 1)) : 0;
    let retry: number | undefined;
    function schedule() {
      window.clearTimeout(retry);
      if (!document.hidden) retry = window.setTimeout(retryLive, delay);
    }
    schedule();
    document.addEventListener("visibilitychange", schedule);
    return () => {
      window.clearTimeout(retry);
      document.removeEventListener("visibilitychange", schedule);
    };
  }, [connection, failedReads, invalidated, pauseLiveRefresh, status]);

  function canWrite() {
    const verified = getConnection();
    return (
      verified.phase === "verified" &&
      loadedConnection.current === verified &&
      currentData !== undefined &&
      currentData.comparison === comparison
    );
  }

  function ready() {
    return !latest.current?.loading && !writing.current && canWrite() && status === "ready";
  }

  function canSaveChanges() {
    const project = data?.project;
    return (
      ready() &&
      project?.archived === false &&
      canEdit(roleIn(data?.shared, project.id)) &&
      !data?.filterError
    );
  }

  async function write(
    request: AbortController,
    operation: (signal: AbortSignal) => Promise<unknown>
  ) {
    writing.current = request;
    setStatus("saving");
    try {
      await operation(request.signal);
    } catch (error) {
      return { error };
    } finally {
      writing.current = null;
    }
  }

  async function saveChange(
    operation: (signal: AbortSignal) => Promise<unknown>,
    confirm?: (next: Awaited<ReturnType<typeof refresh>>) => boolean
  ) {
    if (canSaveChanges()) return commit(operation, confirm);
  }

  async function saveOutsideProject(operation: (signal: AbortSignal) => Promise<unknown>) {
    if (ready()) return commit(operation);
  }

  async function commit(
    operation: (signal: AbortSignal) => Promise<unknown>,
    confirm?: (next: Awaited<ReturnType<typeof refresh>>) => boolean
  ) {
    const request = new AbortController();
    const verified = getConnection();
    const failure = await write(request, operation);
    if (request.signal.aborted) return;
    if (failure && unauthorized(failure.error)) return expire();
    if (failure) {
      setStatus("ready");
      if (verified !== getConnection()) await refresh();
      return failure;
    }
    const refreshed = await refresh();
    if (confirm?.(refreshed) === false) return { error: new PlanningDataError() };
  }

  function saveTaskChange(task: TaskDto, operation: (signal: AbortSignal) => Promise<unknown>) {
    if (task.projectId === projectId) return saveChange(operation);
  }

  function saveLimits(
    view: ViewDto,
    snapshot: ReadonlyMap<string, WipStatusDto>,
    input: ReplaceWipLimitsRequest | MissingWipLimit
  ) {
    if (
      !canSaveChanges() ||
      !data ||
      view.id !== viewId ||
      view.projectId !== projectId ||
      view.layout !== "board" ||
      !sameWipConfig(view, snapshot, data.view, data.wip)
    )
      return { error: new PlanningDataError() };
    const missing = missingWipLimits(data.board, snapshot);
    if ("optionId" in input) {
      if (
        !data.board ||
        data.board === "unsupported" ||
        data.board.fieldId !== view.boardColumnFieldId ||
        data.board.fieldRevision !== input.fieldRevision ||
        !missing.some(({ id }) => id === input.optionId)
      )
        return { error: new PlanningDataError() };
      return saveChange((signal) => removeUnavailableWipLimit(view, input, signal));
    }
    if (missing.length) return { error: new PlanningDataError() };
    return saveChange((signal) => replaceWipLimits(view, input, signal));
  }

  function saveWidths(view: ViewDto, tableColumnWidths: ViewDto["tableColumnWidths"]) {
    if (
      !canSaveChanges() ||
      view.id !== viewId ||
      view.projectId !== projectId ||
      view.layout !== "table" ||
      data?.view?.id !== view.id ||
      data.view.revision !== view.revision
    )
      return { error: new PlanningDataError() };
    return saveChange(
      (signal) => patchView(view, { tableColumnWidths }, signal),
      (next) => {
        const saved = next?.view;
        if (saved?.id !== view.id || saved.layout !== "table") return false;
        const widths = Object.entries(tableColumnWidths);
        return (
          widths.length === Object.keys(saved.tableColumnWidths).length &&
          widths.every(([column, width]) => width === saved.tableColumnWidths[column])
        );
      }
    );
  }

  async function changeTask(task: TaskDto, changes: PatchTaskRequest) {
    const failure = await saveTaskChange(task, (signal) => patchTask(task, changes, signal));
    if (failure) return { initial: task, failure: { changes, error: failure.error } };
  }

  async function changeTasks(
    view: ViewDto,
    selected: TaskDto[],
    changes: Partial<Pick<TaskDto, "status" | "priority">>
  ) {
    if (
      !canSaveChanges() ||
      !data ||
      data.view?.id !== view.id ||
      data.view.revision !== view.revision ||
      view.id !== viewId ||
      view.layout !== "table" ||
      view.projectId !== projectId
    )
      return { error: new PlanningDataError() };

    const current = new Map(data.tasks.map((row) => [row.id, row.revision]));
    if (
      selected.some(
        (row) =>
          row.projectId !== projectId ||
          row.parentTaskId !== null ||
          current.get(row.id) !== row.revision
      )
    )
      return { error: new PlanningDataError() };
    return saveChange((signal) => patchTasks(projectId, selected, changes, signal), Boolean);
  }

  async function changeFieldValue(
    view: ViewDto,
    task: TaskDto,
    field: FieldDto,
    value: FieldValueDto | null
  ) {
    const board = data?.board;
    if (
      !canSaveChanges() ||
      !data ||
      data.view?.id !== view.id ||
      data.view.revision !== view.revision ||
      data.view.layout !== view.layout ||
      view.id !== viewId ||
      view.layout === "roadmap" ||
      view.projectId !== projectId ||
      task.projectId !== projectId ||
      task.parentTaskId !== null ||
      field.projectId !== projectId ||
      !data.tasks.some((row) => row.id === task.id && row.revision === task.revision) ||
      (board &&
        board !== "unsupported" &&
        board.fieldId === field.id &&
        board.fieldRevision !== field.revision)
    )
      return { error: new PlanningDataError(), revision: task.revision };

    let revision = task.revision;
    const failure = await saveChange(
      async (signal) => {
        const budget = AbortSignal.any([signal, AbortSignal.timeout(30000)]);
        ({ revision } = await setFieldValue(task, field, value, budget));
      },
      (next) => {
        if (!next || next.filterError || next.board === "unsupported") return false;
        const current = next.tasks.find((row) => row.id === task.id);
        return !current || BigInt(current.revision) >= BigInt(revision);
      }
    );
    if (failure) return { ...failure, revision };
  }

  async function changeRoadmapDates(
    view: ViewDto,
    task: TaskDto,
    dates: Pick<RoadmapTaskDto, "start" | "end">
  ) {
    if (view.layout !== "roadmap" || view.id !== viewId || view.projectId !== projectId) return;
    let saved: Awaited<ReturnType<typeof setRoadmapTaskDates>> | undefined;
    const failure = await saveTaskChange(task, async (signal) => {
      saved = await setRoadmapTaskDates(view, task, dates, signal);
    });
    return failure ?? (saved && { saved });
  }

  const savedFilter = data?.view?.filter ?? "";
  const filter = override ?? savedFilter;

  function moveTask(view: ViewDto, task: TaskDto, input: MoveTaskRequest) {
    if (
      (data?.taskOverride ?? filter) ||
      data?.view?.sort.length ||
      data?.view?.boardSwimlane === "priority" ||
      view.projectId !== projectId ||
      view.id !== viewId
    )
      return;
    return saveTaskChange(task, (signal) => moveViewTask(view, task.id, input, signal));
  }

  function moveColumn(view: ViewDto, task: TaskDto, input: MoveBoardTaskRequest) {
    if (
      filter ||
      data?.view?.sort.length ||
      view.projectId !== projectId ||
      view.id !== viewId ||
      view.layout !== "board" ||
      data?.view?.boardSwimlane === "priority" ||
      data?.view?.boardColumnFieldId !== input.fieldId
    )
      return;
    return saveTaskChange(task, (signal) => moveViewColumn(view, task, input, signal));
  }

  const reconnecting =
    connection.phase === "checking" ||
    (connection.phase === "verified" &&
      data !== undefined &&
      loadedConnection.current !== connection);
  return {
    data,
    currentData,
    filter,
    savedFilter,
    status,
    canWrite,
    reconnecting,
    disabled: status !== "ready" || reconnecting || connection.phase === "offline",
    refresh,
    expire,
    saveOutsideProject,
    changeTask,
    changeTasks,
    changeFieldValue,
    changeRoadmapDates,
    moveTask,
    moveColumn,
    saveLimits,
    saveWidths,
    wip: currentData?.view?.id === viewId ? currentData?.wip : undefined,
  };
}
