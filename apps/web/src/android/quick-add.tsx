import { taskSchema } from "@milestones/contracts";
import { type Account, code, createTask, needsSession } from "@web/android/api";
import { Modal } from "@web/workspace/controls";
import { type SubmitEvent, useEffect, useRef, useState } from "react";

type Props = {
  account: Account;
  project: string;
  verified: boolean;
  draft: string;
  update: (title: string) => void;
  review: boolean;
  recheck: () => void;
  close: (keep: boolean) => void;
};

export function QuickAdd({
  account,
  project,
  verified,
  draft,
  update,
  review,
  recheck,
  close,
}: Props) {
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const [uncertain, setUncertain] = useState(false);
  const pending = useRef(false);
  useEffect(
    () => () => {
      pending.current = false;
    },
    []
  );

  function cancel() {
    if (!pending.current) close(uncertain);
  }

  function failed(failure: unknown) {
    if (!pending.current) return;
    if (needsSession(failure)) recheck();
    if (code(failure) === "TITLE") {
      setError("Check the task name and try again.");
    } else {
      setUncertain(true);
      setError("Couldn’t confirm the save. Check the task list before trying again.");
    }
  }

  async function submit(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!verified || pending.current || uncertain) return;
    if (!navigator.onLine) return setError("Connect to the internet before creating a task.");
    const title = draft.trim();
    if (!taskSchema.shape.title.safeParse(title).success)
      return setError("Enter a title between 1 and 160 characters.");
    pending.current = true;
    setSaving(true);
    setError("");
    try {
      await createTask(account, project, title);
      if (pending.current) close(false);
    } catch (failure) {
      failed(failure);
    } finally {
      if (pending.current) setSaving(false);
      pending.current = false;
    }
  }

  if (!verified) return null;
  return (
    <Modal title="New Task" variant="small-dialog" close={cancel}>
      <form className="dialog-form" onSubmit={submit}>
        <label>
          Task Name
          <input
            value={draft}
            required
            disabled={saving || uncertain}
            onChange={(event) => update(event.currentTarget.value)}
          />
        </label>
        {review && !uncertain && (
          <p role="status">Check whether the task already exists before creating it again.</p>
        )}
        {error && <p role="alert">{error}</p>}
        <div className="form-actions">
          {uncertain ? (
            <button type="button" className="primary" onClick={() => close(true)}>
              Review Tasks
            </button>
          ) : (
            <>
              <button type="button" className="control" disabled={saving} onClick={cancel}>
                Cancel
              </button>
              <button type="submit" className="primary" disabled={saving}>
                {saving ? "Saving…" : review ? "Create Again" : "Create Task"}
              </button>
            </>
          )}
        </div>
      </form>
    </Modal>
  );
}
