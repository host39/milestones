import type { ListResponse, PatchTaskRequest, TaskDto } from "@milestones/contracts";
import { ApiError } from "@web/api/errors";
import {
  listGoals,
  listProjects,
  listTasks,
  listViews,
  PlanningDataError,
  patchTask,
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
  signal: AbortSignal
) {
  const [goals, active, archived] = await Promise.all([
    collect(listGoals, signal),
    collect(listProjects, signal),
    collect((page, signal) => listProjects({ ...page, archived: true }, signal), signal),
  ]);
  const projects = [...active, ...archived];
  if (new Set(projects.map((item) => item.id)).size !== projects.length)
    throw new PlanningDataError();
  const project = projects.find((item) => item.id === projectId);
  const [tasks, views] = project
    ? await Promise.all([
        viewId ? collect((page, signal) => listTasks(project.id, page, signal), signal) : [],
        collect((page, signal) => listViews(project.id, page, signal), signal),
      ])
    : [[], []];
  if (tasks.some((task) => task.projectId !== projectId || task.parentTaskId !== null))
    throw new PlanningDataError();
  if (views.some((view) => view.projectId !== projectId)) throw new PlanningDataError();
  return { goals, projects, project, tasks, views };
}

export function unauthorized(error: unknown) {
  return error instanceof ApiError && [401, 403].includes(error.status);
}

export function usePlanning(
  projectId: string | undefined,
  viewId: string | undefined,
  recheck: () => void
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
      const next = await load(projectId, viewId, signal);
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
  }, [projectId, viewId, expire]);

  useEffect(() => {
    void refresh();
    return () => pending.current?.abort();
  }, [refresh]);

  async function changeTask(task: TaskDto, changes: PatchTaskRequest) {
    if (
      pending.current ||
      status !== "ready" ||
      data?.project?.archived !== false ||
      task.projectId !== projectId
    )
      return;
    const request = new AbortController();
    pending.current = request;
    setStatus("saving");
    try {
      await patchTask(task, changes, request.signal);
    } catch (error) {
      if (request.signal.aborted) return;
      pending.current = null;
      if (unauthorized(error)) return expire();
      setStatus("ready");
      return { initial: task, failure: { changes, error } };
    }
    if (!request.signal.aborted) await refresh();
  }

  return { data, status, refresh, expire, changeTask };
}
