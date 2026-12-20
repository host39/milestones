import type { SharedTaskDto } from "@milestones/contracts";
import { ApiError } from "@web/api/errors";
import { needsShareSession, readSharedTask, saveSharedTask } from "@web/api/sharing";
import { taskPriority, taskStatus } from "@web/planning/lists";
import { TaskChoices } from "@web/planning/task-choices";
import { Modal } from "@web/workspace/controls";
import { useEffect, useEffectEvent, useRef, useState } from "react";

type Version = Awaited<ReturnType<typeof readSharedTask>>;
type Choices = Pick<SharedTaskDto, "status" | "priority">;

export function SharedTaskEditor({
  owner,
  project,
  task,
  close,
  refresh,
  recheck,
}: {
  owner: string;
  project: string;
  task: string;
  close: () => void;
  refresh: () => void;
  recheck: () => void;
}) {
  const [current, setCurrent] = useState<Version>();
  const [draft, setDraft] = useState<Choices>();
  const [busy, setBusy] = useState(false);
  const [stale, setStale] = useState(false);
  const [message, setMessage] = useState("");
  const [review, setReview] = useState(false);
  const pending = useRef<AbortController | null>(null);
  const patch = {
    ...(draft && draft.status !== current?.data.status && { status: draft.status }),
    ...(draft && draft.priority !== current?.data.priority && { priority: draft.priority }),
  };
  const changed = Boolean(patch.status || patch.priority);

  function accessEnded(error: unknown) {
    if (needsShareSession(error)) {
      close();
      recheck();
      return true;
    }
    if (error instanceof ApiError && error.status === 404) {
      close();
      refresh();
      return true;
    }
    return false;
  }

  async function run(
    action: (signal: AbortSignal) => Promise<void>,
    failure: (error: unknown) => void
  ) {
    if (pending.current) return;
    const request = new AbortController();
    pending.current = request;
    setBusy(true);
    setMessage("");
    try {
      await action(request.signal);
    } catch (error) {
      if (!request.signal.aborted && !accessEnded(error)) failure(error);
    } finally {
      if (!request.signal.aborted) {
        pending.current = null;
        setBusy(false);
      }
    }
  }

  function load() {
    void run(
      async (signal) => {
        const latest = await readSharedTask(project, task, owner, signal);
        if (signal.aborted) return;
        setCurrent(latest);
        setDraft({ status: latest.data.status, priority: latest.data.priority, ...patch });
        setReview(stale);
        setStale(false);
      },
      () => setMessage("Couldn’t load the shared task.")
    );
  }

  function save() {
    if (!current || stale || !changed) return;
    void run(
      async (signal) => {
        await saveSharedTask(project, task, owner, current.etag, patch, signal);
        if (signal.aborted) return;
        close();
        refresh();
      },
      (error) => {
        setReview(false);
        setStale(true);
        setMessage(
          error instanceof ApiError && error.status === 412
            ? "The task changed. Refresh to review your edits."
            : "Couldn’t confirm the save. Refresh to check the task."
        );
      }
    );
  }

  const open = useEffectEvent(load);
  useEffect(() => {
    open();
    return () => {
      pending.current?.abort();
      pending.current = null;
    };
  }, []);

  return (
    <Modal
      title="Edit Shared Task"
      variant="small-dialog"
      close={() => {
        if (!busy) close();
      }}
    >
      <form
        className="dialog-form"
        onSubmit={(event) => {
          event.preventDefault();
          if (current && !stale) save();
          else load();
        }}
      >
        {current && <h3>{current.data.title}</h3>}
        {draft && (
          <fieldset disabled={busy || stale}>
            <TaskChoices
              draft={draft}
              update={(field, value) => setDraft({ ...draft, [field]: value })}
            />
          </fieldset>
        )}
        {message && <p role="alert">{message}</p>}
        {review && current && (
          <p role="status">
            Review your edits before saving. Current values are {taskStatus[current.data.status]}{" "}
            and {taskPriority[current.data.priority]} priority.
          </p>
        )}
        <div className="form-actions">
          <button type="button" className="control" disabled={busy} onClick={close}>
            Cancel
          </button>
          <button
            type="submit"
            className="primary"
            disabled={busy || Boolean(current && !stale && !changed)}
          >
            {current && !stale ? "Save Changes" : "Refresh"}
          </button>
        </div>
      </form>
    </Modal>
  );
}
