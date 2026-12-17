import { taskSchema } from "@milestones/contracts";
import { type Account, code, needsSession, type Task, taskDetails } from "@web/android/api";
import { ConnectionStatus } from "@web/planning/connection";
import { taskStatus } from "@web/planning/lists";
import { Modal } from "@web/workspace/controls";
import { useEffect, useRef, useState } from "react";

const actions = {
  ready: "Save Changes",
  saving: "Saving…",
  stale: "Refresh",
  refreshing: "Refreshing…",
  review: "Save Changes",
  missing: undefined,
};

type Props = {
  account: Account;
  project: string;
  initial: Task;
  verified: boolean;
  recheck: () => void;
  close: (refresh: boolean) => void;
};

export function StatusEditor({ account, project, initial, verified, recheck, close }: Props) {
  const [task, setTask] = useState(initial);
  const [draft, setDraft] = useState(initial.status);
  const [state, setState] = useState<keyof typeof actions>("ready");
  const [error, setError] = useState("");
  const [online, setOnline] = useState(navigator.onLine);
  const pending = useRef(false);
  useEffect(() => {
    const update = () => setOnline(navigator.onLine);
    window.addEventListener("offline", update);
    window.addEventListener("online", update);
    return () => {
      pending.current = false;
      window.removeEventListener("offline", update);
      window.removeEventListener("online", update);
    };
  }, []);

  const busy = state === "saving" || state === "refreshing";
  const refresh = state === "stale" || state === "refreshing";
  const changed = draft !== task.status;
  const locked = !online || busy || state === "missing";
  const disabled = locked || (!refresh && !changed);
  const action = actions[state];

  function cancel() {
    if (!pending.current) close(state !== "ready");
  }

  function failed(error: unknown) {
    if (!pending.current) return;
    if (needsSession(error)) return recheck();
    if (code(error) === "MISSING") {
      setState("missing");
      return setError("This task is no longer available.");
    }
    setState("stale");
    if (refresh) return setError("Couldn’t refresh the task. Try again.");
    setError(
      code(error) === "CONFLICT"
        ? "The task changed. Refresh to review your edits."
        : "Couldn’t confirm the save. Refresh to check the task."
    );
  }

  async function submit() {
    if (pending.current || disabled || !navigator.onLine) return;
    pending.current = true;
    setState(refresh ? "refreshing" : "saving");
    setError("");
    try {
      const latest = await taskDetails(account, project, task, refresh ? undefined : draft);
      if (!pending.current) return;
      if (!refresh) return close(true);
      setTask(latest);
      setState("review");
    } catch (error) {
      failed(error);
    } finally {
      pending.current = false;
    }
  }

  if (!verified) return null;
  return (
    <Modal title="Task Details" variant="task-editor" close={cancel}>
      <div className="dialog-form">
        <h3 className="task-title">{task.title}</h3>
        {!online && <ConnectionStatus availability={{ status: "offline" }} />}
        <label>
          Status
          <select
            value={draft}
            disabled={locked || refresh}
            onChange={(event) => setDraft(taskSchema.shape.status.parse(event.currentTarget.value))}
          >
            {Object.entries(taskStatus).map(([value, label]) => (
              <option key={value} value={value}>
                {label}
              </option>
            ))}
          </select>
        </label>
        {error && <p role="alert">{error}</p>}
        {state === "review" && (
          <p role="status">
            {changed
              ? `Current status on the server is ${taskStatus[task.status]}. Review your edit before saving.`
              : "Your edit is already saved."}
          </p>
        )}
        <div className="form-actions">
          <button type="button" className="control" disabled={busy} onClick={cancel}>
            Cancel
          </button>
          {action && (
            <button type="button" className="primary" disabled={disabled} onClick={submit}>
              {action}
            </button>
          )}
        </div>
      </div>
    </Modal>
  );
}
