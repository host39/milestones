import type {
  ListResponse,
  MoveTaskRequest,
  PatchTaskRequest,
  ProjectDto,
  TaskDto,
  ViewDto,
} from "@milestones/contracts";
import { ApiError } from "@web/api/errors";
import {
  listGoals,
  listPlanningTasks,
  listProjects,
  listViews,
  listViewTasks,
  moveViewTask,
  PlanningDataError,
  patchTask,
  type TaskSelection,
} from "@web/api/planning";
import { useCallback, useEffect, useRef, useState } from "react";

type ReadPage<T> = (
  page: { limit: number; offset: number },
  signal: AbortSignal
) => Promise<ListResponse<T>>;

// Offset pagination can skip or repeat rows if another client changes the list.
async function collect<T extends { id: string }>(read: ReadPage<T>, signal: AbortSignal) {
  const rows = new Map<string, T>();
  let total: number | undefined;
  do {
    const page = await read({ limit: 100, offset: rows.size }, signal);
    total ??= page.total;
    if (
      page.total !== total ||
      page.items.length > 100 ||
      rows.size + page.items.length > total ||
      (!page.items.length && rows.size < total)
    )
      throw new PlanningDataError();
    for (const item of page.items) {
      if (rows.has(item.id)) throw new PlanningDataError();
      rows.set(item.id, item);
    }
  } while (rows.size < total);
  return [...rows.values()];
}

async function load(
  projectId: string | undefined,
  viewId: string | undefined,
  override: string | undefined,
  signal: AbortSignal,
  selection: TaskSelection | undefined
) {
  const [goals, active, archived] = await Promise.all([
    collect(listGoals, signal),
    collect(listProjects, signal),
    collect((page, signal) => listProjects({ ...page, archived: true }, signal), signal),
  ]);
  const projects = [...active, ...archived];
  if (new Set(projects.map((item) => item.id)).size !== projects.length)
    throw new PlanningDataError();
  if (selection) {
    const tasks = await compareTasks(selection, active, signal);
    return { goals, projects, tasks, views: [], selection, override };
  }
  const project = projects.find((item) => item.id === projectId);
  const views = project
    ? await collect((page, signal) => listViews(project.id, page, signal), signal)
    : [];
  if (views.some((view) => view.projectId !== projectId)) throw new PlanningDataError();
  const view = views.find((item) => item.id === viewId);
  const { tasks, filterError } = view ? await loadTasks(view, override, signal) : { tasks: [] };
  if (tasks.some((task) => task.projectId !== projectId || task.parentTaskId !== null))
    throw new PlanningDataError();
  return { goals, projects, project, tasks, views, view, override, filterError, selection };
}

async function compareTasks(selection: TaskSelection, active: ProjectDto[], signal: AbortSignal) {
  if (!selection.projectIds.length && !selection.goalIds.length) return [];
  const projects = new Set(selection.projectIds);
  const goals = new Set(selection.goalIds);
  const scope = new Set(
    active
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

async function loadTasks(
  view: ViewDto,
  override: string | undefined,
  signal: AbortSignal
): Promise<{ tasks: TaskDto[]; filterError?: ApiError }> {
  try {
    return {
      tasks: await collect(
        (page, signal) => listViewTasks(view, { ...page, filter: override }, signal),
        signal
      ),
    };
  } catch (error) {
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

export function unauthorized(error: unknown) {
  return error instanceof ApiError && [401, 403].includes(error.status);
}

export function usePlanning(
  projectId: string | undefined,
  viewId: string | undefined,
  override: string | undefined,
  recheck: () => void,
  selection?: TaskSelection
) {
  const [data, setData] = useState<Awaited<ReturnType<typeof load>>>();
  const [status, setStatus] = useState<"loading" | "ready" | "saving" | "failed">("loading");
  const pending = useRef<AbortController | null>(null);

  const expire = useCallback(() => {
    setData(undefined);
    setStatus("failed");
    recheck();
  }, [recheck]);

  const refresh = useCallback(async () => {
    pending.current?.abort();
    const request = new AbortController();
    pending.current = request;
    setStatus("loading");

    try {
      // Bound the entire paginated refresh, even if each page is individually fast.
      const signal = AbortSignal.any([request.signal, AbortSignal.timeout(60000)]);
      const next = await load(projectId, viewId, override, signal, selection);
      if (request.signal.aborted) return;
      setData(next);
      setStatus("ready");
      return next;
    } catch (error) {
      if (request.signal.aborted) return;
      request.abort();
      if (unauthorized(error)) expire();
      else setStatus("failed");
    } finally {
      if (pending.current === request) pending.current = null;
    }
  }, [projectId, viewId, override, selection, expire]);

  useEffect(() => {
    void refresh();
    return () => pending.current?.abort();
  }, [refresh]);

  async function saveTaskChange(
    task: TaskDto,
    operation: (signal: AbortSignal) => Promise<unknown>
  ) {
    if (
      pending.current ||
      status !== "ready" ||
      data?.project?.archived !== false ||
      data.override !== override ||
      data.filterError ||
      task.projectId !== projectId
    )
      return;
    const request = new AbortController();
    pending.current = request;
    setStatus("saving");
    try {
      await operation(request.signal);
    } catch (error) {
      if (request.signal.aborted) return;
      pending.current = null;
      if (unauthorized(error)) return expire();
      setStatus("ready");
      return { error };
    }
    if (!request.signal.aborted) await refresh();
  }

  async function changeTask(task: TaskDto, changes: PatchTaskRequest) {
    const failure = await saveTaskChange(task, (signal) => patchTask(task, changes, signal));
    if (failure) return { initial: task, failure: { changes, error: failure.error } };
  }

  const savedFilter = data?.view?.filter ?? "";
  const filter = override ?? savedFilter;

  function moveTask(view: ViewDto, task: TaskDto, input: MoveTaskRequest) {
    if (filter || data?.view?.sort.length || view.projectId !== projectId || view.id !== viewId)
      return;
    return saveTaskChange(task, (signal) => moveViewTask(view, task.id, input, signal));
  }

  return { data, filter, savedFilter, status, refresh, expire, changeTask, moveTask };
}
