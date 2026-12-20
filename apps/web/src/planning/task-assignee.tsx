import { ApiError } from "@web/api/errors";
import { needsShareSession } from "@web/api/sharing";
import {
  type AssignmentScope,
  changeTaskAssignee,
  readTaskAssignment,
} from "@web/api/task-assignees";
import { SharingPagination, sharingPageSize } from "@web/planning/sharing-pagination";
import { useEffect, useRef, useState } from "react";

type Props = AssignmentScope & {
  online: boolean;
  canEdit: boolean;
  expire: () => void;
};

export function TaskAssignee({ online, ...props }: Props) {
  const [open, setOpen] = useState(false);
  return (
    <details className="dialog-form" onToggle={(event) => setOpen(event.currentTarget.open)}>
      <summary>Assignee</summary>
      {open && (online ? <Assignment {...props} /> : <p>Reconnect to view the assignee.</p>)}
    </details>
  );
}

function Assignment({ owner, project, task, canEdit, expire }: Omit<Props, "online">) {
  const [query, setQuery] = useState({ offset: 0 });
  const [result, setResult] = useState<Awaited<ReturnType<typeof readTaskAssignment>> | "failed">();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const mutation = useRef<AbortController | null>(null);

  useEffect(() => () => mutation.current?.abort(), []);

  useEffect(() => {
    const request = new AbortController();
    setResult(undefined);
    void readTaskAssignment(
      { owner, project, task },
      sharingPageSize,
      query.offset,
      request.signal
    ).then(
      (value) => {
        if (!request.signal.aborted) setResult(value);
      },
      (failure: unknown) => {
        if (request.signal.aborted) return;
        if (needsShareSession(failure)) expire();
        else setResult("failed");
      }
    );
    return () => request.abort();
  }, [owner, project, task, query, expire]);

  function handleSaveError(failure: unknown) {
    if (needsShareSession(failure)) return expire();
    const unavailable = failure instanceof ApiError && failure.status === 404;
    if (unavailable) setQuery({ offset: query.offset });
    setError(
      unavailable
        ? "The task or member is no longer available."
        : "Couldn’t update the assignee. Try again."
    );
  }

  async function save(next: string | null) {
    if (!canEdit || mutation.current) return;
    const request = new AbortController();
    mutation.current = request;
    setBusy(true);
    setError(undefined);
    try {
      await changeTaskAssignee({ owner, project, task }, next, request.signal);
      request.signal.throwIfAborted();
      setQuery({ offset: query.offset });
    } catch (failure) {
      if (request.signal.aborted) return;
      handleSaveError(failure);
    } finally {
      mutation.current = null;
      if (!request.signal.aborted) setBusy(false);
    }
  }

  return (
    <section aria-label="Task assignment">
      {error && <p role="alert">{error}</p>}
      {result === "failed" && (
        <div className="form-actions">
          <p role="alert">Couldn’t load the assignee.</p>
          <button
            type="button"
            className="control"
            onClick={() => setQuery({ offset: query.offset })}
          >
            Retry
          </button>
        </div>
      )}
      {!result && <p role="status">Loading assignee…</p>}
      {result && result !== "failed" && (
        <>
          <div className="form-actions">
            <p>
              {result.assignee
                ? `Assigned to ${result.assignee.displayName ?? "an unavailable member"}`
                : "Unassigned"}
            </p>
            {result.assignee && canEdit && (
              <button
                type="button"
                className="control"
                disabled={busy}
                onClick={() => void save(null)}
              >
                Clear Assignee
              </button>
            )}
          </div>
          {canEdit && (
            <>
              {result.candidates.items.length === 0 && <p>No eligible members on this page.</p>}
              {result.candidates.items.map((member) => (
                <button
                  key={member.id}
                  type="button"
                  className="control"
                  disabled={busy || member.id === result.assignee?.id}
                  onClick={() => void save(member.id)}
                >
                  Assign to {member.displayName ?? member.id}
                </button>
              ))}
              <SharingPagination
                offset={query.offset}
                total={result.candidates.total}
                disabled={busy}
                select={(offset) => setQuery({ offset })}
              />
            </>
          )}
        </>
      )}
    </section>
  );
}
