import { createGoalRequestSchema } from "@milestones/contracts";
import { type Account, type Creation, code, create, needsSession } from "@web/android/api";
import { ConnectionStatus } from "@web/planning/connection";
import { Modal } from "@web/workspace/controls";
import { type SubmitEvent, useEffect, useRef, useState } from "react";

type Scope = { project?: { id: string }; goal?: { id: string }; goals?: boolean };

function creation({ project, goal, goals }: Scope): Creation {
  if (project) return { kind: "Task", project: project.id };
  if (goals) return { kind: "Goal" };
  return { kind: "Project", goalId: goal?.id === "unassigned" ? undefined : goal?.id };
}

export function useQuickAdd(scope: Scope, refresh: () => void) {
  const target = creation(scope);
  const key =
    target.kind === "Task"
      ? target.project
      : target.kind === "Project"
        ? (target.goalId ?? "unassigned")
        : "goals";
  const scopeKey = `${target.kind}:${key}`;
  const [open, setOpen] = useState(false);
  const [drafts, setDrafts] = useState<Record<string, { title: string; review: boolean }>>({});
  const draft = drafts[scopeKey];
  const review = Boolean(draft?.review);

  function update(title: string) {
    setDrafts((current) => ({ ...current, [scopeKey]: { title, review } }));
  }

  function close(keep: boolean) {
    setOpen(false);
    refresh();
    setDrafts((current) => {
      if (keep && draft) return { ...current, [scopeKey]: { ...draft, review: true } };
      const next = { ...current };
      delete next[scopeKey];
      return next;
    });
  }

  function reviewTask(projectId: string, title: string) {
    if (open || draft || target.kind !== "Task" || target.project !== projectId) return false;
    update(title);
    setOpen(true);
    return true;
  }

  return {
    reviewTask,
    target,
    open,
    show: () => setOpen(true),
    taskDraft: open && target.kind === "Task",
    draft: draft?.title ?? "",
    review,
    update,
    close,
  };
}

export function AddButton({
  draft: { target, review, show },
  ready,
}: {
  draft: Pick<ReturnType<typeof useQuickAdd>, "target" | "review" | "show">;
  ready: boolean;
}) {
  const { kind } = target;
  return (
    <button type="button" className="primary" disabled={!ready} onClick={show}>
      {review ? `Review ${kind} Draft` : `New ${kind}`}
    </button>
  );
}

type Props = {
  account: Account;
  target: Creation;
  verified: boolean;
  online: boolean;
  ready: boolean;
  retry?: () => void;
  draft: string;
  update: (title: string) => void;
  review: boolean;
  recheck: () => void;
  close: (keep: boolean) => void;
};

export function QuickAdd({
  account,
  target,
  verified,
  online,
  ready,
  retry,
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
  const { kind } = target;
  const name = kind.toLowerCase();
  const locked = !online || !ready || saving || uncertain;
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
      setError(`Check the ${name} name and try again.`);
    } else {
      setUncertain(true);
      setError(`Couldn’t confirm the save. Check the ${name} list before trying again.`);
    }
  }

  async function submit(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!verified || pending.current || locked || !navigator.onLine || document.hidden) return;
    const title = draft.trim();
    if (!createGoalRequestSchema.shape.title.safeParse(title).success)
      return setError("Enter a title between 1 and 160 characters.");
    pending.current = true;
    setSaving(true);
    setError("");
    try {
      await create(account, target, title);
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
    <Modal title={`New ${kind}`} variant="small-dialog" close={cancel}>
      <form className="dialog-form" onSubmit={submit}>
        {!online ? (
          <ConnectionStatus availability={{ status: "offline" }} />
        ) : (
          !ready && <ConnectionStatus availability={{ status: "reconnecting", retry }} />
        )}
        <label>
          {`${kind} Name`}
          <input
            value={draft}
            required
            disabled={locked}
            onChange={(event) => update(event.currentTarget.value)}
          />
        </label>
        {review && !uncertain && (
          <p role="status">Check whether the {name} already exists before creating it again.</p>
        )}
        {error && <p role="alert">{error}</p>}
        <div className="form-actions">
          {uncertain ? (
            <button type="button" className="primary" onClick={() => close(true)}>
              {`Review ${kind}s`}
            </button>
          ) : (
            <>
              <button type="button" className="control" disabled={saving} onClick={cancel}>
                Cancel
              </button>
              <button type="submit" className="primary" disabled={locked}>
                {saving ? "Saving…" : review ? "Create Again" : `Create ${kind}`}
              </button>
            </>
          )}
        </div>
      </form>
    </Modal>
  );
}
