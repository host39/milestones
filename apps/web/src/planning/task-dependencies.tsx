import type { DependencyDto, TaskDto } from "@milestones/contracts";
import { ApiError } from "@web/api/errors";
import { addTaskDependency, removeTaskDependency } from "@web/api/planning";
import type { PlanningWriteAccess } from "@web/planning/connection";
import { readTaskDependencies, unauthorized } from "@web/planning/data";
import { useCallback, useEffect, useRef, useState } from "react";

type Snapshot = Awaited<ReturnType<typeof readTaskDependencies>>;

type Props = {
  task: TaskDto;
  locked?: boolean;
  expanded?: boolean;
  predecessorId?: string;
  access: PlanningWriteAccess;
  expire: () => void;
  refresh: () => Promise<unknown>;
};

export function TaskDependencies({
  task,
  locked,
  expanded,
  predecessorId,
  access,
  expire,
  refresh,
}: Props) {
  const [open, setOpen] = useState(false);
  const visible = open || expanded;
  const [snapshot, setSnapshot] = useState<Snapshot>();
  const [choice, setChoice] = useState(predecessorId ?? "");
  const availableChoice =
    snapshot?.tasks.some(({ id }) => id === choice) &&
    !snapshot.edges.some(({ blocker }) => blocker.id === choice)
      ? choice
      : "";
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const mutation = useRef<AbortController | null>(null);
  const online = !access.availability;

  const reading = useRef<AbortController | null>(null);
  useEffect(() => () => mutation.current?.abort(), []);
  const load = useCallback(() => {
    reading.current?.abort();
    const request = new AbortController();
    reading.current = request;
    const signal = AbortSignal.any([request.signal, AbortSignal.timeout(30_000)]);
    setSnapshot(undefined);
    setError("");
    void readTaskDependencies(task, signal).then(
      (data) => {
        if (!request.signal.aborted) setSnapshot(data);
      },
      (failure: unknown) => {
        if (request.signal.aborted) return;
        if (unauthorized(failure)) expire();
        else setError("Couldn’t load the dependencies.");
      }
    );
  }, [expire, task]);

  useEffect(() => {
    if (visible && online) {
      load();
      return () => reading.current?.abort();
    }
  }, [load, online, visible]);

  function failed(failure: unknown) {
    if (unauthorized(failure)) return expire();
    if (failure instanceof ApiError && [400, 422].includes(failure.status)) {
      setError("Couldn’t save the dependency. Check for a duplicate or a cycle.");
      return;
    }
    setSnapshot(undefined);
    setError("Couldn’t confirm the change. Refresh the dependencies before trying again.");
  }

  async function update(
    save: (current: Snapshot, signal: AbortSignal) => Promise<DependencyDto[]>
  ) {
    if (!snapshot || locked || mutation.current || !access.canWrite()) return;
    const request = new AbortController();
    mutation.current = request;
    const signal = AbortSignal.any([request.signal, AbortSignal.timeout(30_000)]);
    setBusy(true);
    setError("");
    try {
      const edges = await save(snapshot, signal);
      if (request.signal.aborted) return;
      setSnapshot({ ...snapshot, edges });
      setChoice("");
      void refresh();
    } catch (failure) {
      if (!request.signal.aborted) failed(failure);
    } finally {
      mutation.current = null;
      if (!request.signal.aborted) setBusy(false);
    }
  }

  function change(edge?: DependencyDto) {
    if (edge)
      return update(async (current, signal) => {
        await removeTaskDependency(edge, signal);
        return current.edges.filter(({ id }) => id !== edge.id);
      });
    if (availableChoice)
      return update(async (current, signal) => {
        const added = await addTaskDependency(task.projectId, availableChoice, task.id, signal);
        return [...current.edges, added];
      });
    return Promise.resolve();
  }

  const fields = visible && (
    <DependencyFields
      snapshot={online ? snapshot : undefined}
      choice={availableChoice}
      error={error}
      disabled={Boolean(locked) || !online || busy}
      online={online}
      onChoice={setChoice}
      reload={load}
      change={change}
    />
  );
  if (expanded) return <div className="dialog-form">{fields}</div>;
  return (
    <details className="dialog-form" onToggle={(event) => setOpen(event.currentTarget.open)}>
      <summary>Dependencies</summary>
      {fields}
    </details>
  );
}

function DependencyFields({
  snapshot,
  choice,
  error,
  disabled,
  online,
  onChoice,
  reload,
  change,
}: {
  snapshot?: Snapshot;
  choice: string;
  error: string;
  disabled: boolean;
  online: boolean;
  onChoice: (id: string) => void;
  reload: () => void;
  change: (edge?: DependencyDto) => Promise<void>;
}) {
  if (!online) return <p>Dependencies are unavailable offline.</p>;
  if (!snapshot)
    return error ? (
      <div role="alert">
        <p>{error}</p>
        <button type="button" className="control" onClick={reload}>
          Refresh Dependencies
        </button>
      </div>
    ) : (
      <p role="status">Loading dependencies…</p>
    );

  const titles = new Map(snapshot.tasks.map(({ id, title }) => [id, title]));
  const existing = new Set(snapshot.edges.map(({ blocker }) => blocker.id));
  return (
    <>
      {snapshot.edges.length ? (
        <ul aria-label="Predecessors">
          {snapshot.edges.map((edge) => {
            const title = titles.get(edge.blocker.id) ?? "Another task";
            return (
              <li key={edge.id} className="field-entry">
                <span>{title}</span>
                <button
                  type="button"
                  className="control"
                  aria-label={`Remove dependency on ${title}`}
                  disabled={disabled}
                  onClick={() => void change(edge)}
                >
                  Remove
                </button>
              </li>
            );
          })}
        </ul>
      ) : (
        <p>No predecessors.</p>
      )}
      <label>
        Predecessor
        <select
          value={choice}
          disabled={disabled}
          onChange={(event) => onChoice(event.currentTarget.value)}
        >
          <option value="">Choose a Task</option>
          {snapshot.tasks
            .filter(({ id }) => !existing.has(id))
            .map(({ id, title }) => (
              <option key={id} value={id}>
                {title}
              </option>
            ))}
        </select>
      </label>
      <button
        type="button"
        className="control"
        disabled={disabled || !choice}
        onClick={() => void change()}
      >
        Add Dependency
      </button>
      {error && <p role="alert">{error}</p>}
    </>
  );
}
