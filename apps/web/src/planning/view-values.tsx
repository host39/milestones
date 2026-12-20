import type { FieldDto, TaskDto, ViewDto, ViewValuesDto } from "@milestones/contracts";
import {
  getViewValues,
  OwnerMismatch,
  PlanningDataError,
  type ViewBoardField,
  viewValuesLimit,
} from "@web/api/planning";
import { readProjectFields, unauthorized } from "@web/planning/data";
import { useCallback, useLayoutEffect, useMemo, useRef, useState } from "react";

type Props = {
  view: ViewDto;
  tasks: TaskDto[];
  owner: string;
  filter?: string;
  board?: ViewBoardField;
  ready: boolean;
  expire: () => void;
};

type Snapshot = Omit<Props, "ready" | "expire">;
type Result = {
  snapshot: Snapshot;
  fields?: FieldDto[];
  values?: Map<string, (string | null)[]>;
  failed?: boolean;
};

const cacheCells = 8000;

function nearbyIds(near: Set<HTMLElement>, observed: Set<HTMLElement>, limit: number) {
  const ids = new Set<string>();
  for (const node of near) {
    if (!observed.has(node)) near.delete(node);
    else if (ids.size < limit && node.dataset.viewTask) ids.add(node.dataset.viewTask);
  }
  return ids;
}

function trimValues(values: Map<string, (string | null)[]>, nearby: Set<string>, limit: number) {
  for (const id of values.keys()) {
    if (values.size <= limit) break;
    if (!nearby.has(id)) values.delete(id);
  }
}

function nextTasks(
  nearby: Set<string>,
  candidates: Map<string, TaskDto>,
  values: ReadonlyMap<string, (string | null)[]>,
  limit: number
) {
  const batch: TaskDto[] = [];
  for (const id of nearby) {
    const task = candidates.get(id);
    if (task && !values.has(id)) batch.push(task);
    if (batch.length >= limit) break;
  }
  return batch;
}

export function useViewValues({ view, tasks, owner, filter, board, ready, expire }: Props) {
  const snapshot = useMemo(
    () =>
      ready && view.layout !== "roadmap" && view.visibleFieldIds.length
        ? { view, tasks, owner, filter, board }
        : undefined,
    [view, tasks, owner, filter, board, ready]
  );
  const [result, setResult] = useState<Result>();
  const nodes = useRef(new Set<HTMLElement>());
  const active = useRef<IntersectionObserver>(null);
  const watch = useCallback((node: HTMLElement | null) => {
    if (!node) return;
    nodes.current.add(node);
    active.current?.observe(node);
    return () => {
      nodes.current.delete(node);
      active.current?.unobserve(node);
    };
  }, []);

  useLayoutEffect(() => {
    setResult(undefined);
    if (!snapshot) return;
    const current = snapshot;
    const request = new AbortController();
    if (!snapshot.tasks.length && snapshot.view.layout === "table") {
      // Field values require at least one task, but an empty Table still has resizable headers.
      void readProjectFields(snapshot.view.projectId, request.signal).then(
        (fields) => {
          if (request.signal.aborted) return;
          const visible = new Set(snapshot.view.visibleFieldIds);
          const columns = fields
            .filter(({ id }) => visible.has(id))
            .sort((left, right) => left.order - right.order || left.id.localeCompare(right.id));
          setResult({ snapshot: current, fields: columns });
        },
        (error: unknown) => {
          if (request.signal.aborted) return;
          if (unauthorized(error)) expire();
          else setResult({ snapshot: current, failed: true });
        }
      );
      return () => request.abort();
    }
    const candidates = new Map(snapshot.tasks.map((task) => [task.id, task]));
    const fieldCount = snapshot.view.visibleFieldIds.length;
    const limit = viewValuesLimit(fieldCount);
    const admitted = Math.floor(cacheCells / fieldCount);
    const near = new Set<HTMLElement>();
    const observed = nodes.current;
    const values = new Map<string, (string | null)[]>();
    let frame = 0;
    let running = false;
    let metadata: string | undefined;

    function schedule() {
      if (!running && !frame && !request.signal.aborted) frame = requestAnimationFrame(load);
    }

    function accept({ fields, items }: ViewValuesDto, nearby: Set<string>) {
      const signature = JSON.stringify(fields);
      metadata ??= signature;
      if (metadata !== signature) throw new PlanningDataError();
      for (const { taskId, values: row } of items) values.set(taskId, row);
      trimValues(values, nearby, admitted);
      setResult({ snapshot: current, fields, values: new Map(values) });
    }

    function reject(error: unknown) {
      if (request.signal.aborted) return;
      request.abort();
      observer.disconnect();
      if (unauthorized(error) || error instanceof OwnerMismatch) expire();
      else setResult({ snapshot: current, failed: true });
    }

    async function read(batch: TaskDto[], nearby: Set<string>) {
      try {
        const data = await getViewValues(
          current.view,
          {
            owner: current.owner,
            tasks: batch,
            filter: current.filter,
            board: current.board,
          },
          request.signal
        );
        if (!request.signal.aborted) accept(data, nearby);
      } catch (error) {
        reject(error);
      } finally {
        running = false;
        schedule();
      }
    }

    function load() {
      frame = 0;
      if (request.signal.aborted) return;
      const nearby = nearbyIds(near, observed, admitted);
      const batch = nextTasks(nearby, candidates, values, limit);
      if (!batch.length) return;
      running = true;
      void read(batch, nearby);
    }

    const observer = new IntersectionObserver(
      (entries) => {
        for (const { target, isIntersecting } of entries) {
          if (!(target instanceof HTMLElement)) continue;
          if (isIntersecting) near.add(target);
          else near.delete(target);
        }
        schedule();
      },
      { rootMargin: "128px 0px" }
    );
    active.current = observer;
    for (const node of observed) observer.observe(node);
    return () => {
      request.abort();
      cancelAnimationFrame(frame);
      observer.disconnect();
      active.current = null;
    };
  }, [snapshot, expire]);

  const current = result?.snapshot === snapshot ? result : undefined;
  return {
    watch: snapshot ? watch : undefined,
    fields: current?.fields,
    values: current?.values,
    failed: current?.failed,
  };
}

export type ViewValues = ReturnType<typeof useViewValues>;

export function ViewFieldValue({ field, value }: { field: FieldDto; value: string | null }) {
  return (
    <span
      className="view-field-value"
      data-view-field={field.id}
      data-unset={value === null || undefined}
    >
      <span className="view-field-name">{field.title}</span>
      <span className="view-field-text">
        {value ?? "—"}
        {value !== null && field.unit && <span className="view-field-unit"> {field.unit}</span>}
      </span>
    </span>
  );
}
