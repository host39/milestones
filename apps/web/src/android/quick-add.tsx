import { createGoalRequestSchema } from "@milestones/contracts";
import { type Account, type Creation, code, create, needsSession } from "@web/android/api";
import type { Selection } from "@web/android/selection";
import { ConnectionStatus } from "@web/planning/connection";
import { Modal } from "@web/workspace/controls";
import { NewMenu } from "@web/workspace/dialogs";
import { Plus } from "lucide-react";
import { type SubmitEvent, useEffect, useRef, useState } from "react";

type Scope = Pick<Selection, "home" | "goals" | "goal" | "project">;

function creations({ home, goals, goal, project }: Scope): Creation[] {
  if (project) return [{ kind: "Task", project }];
  if (goal) return [{ kind: "Project", goalId: goal }];
  if (goals) return [{ kind: "Goal" }];
  return home ? [{ kind: "Project" }, { kind: "Goal" }] : [];
}

function draftKey(target: Creation) {
  if (target.kind === "Task") return `Task:${target.project}`;
  return target.kind === "Project" ? `Project:${target.goalId ?? ""}` : "Goal";
}

export function useQuickAdd(scope: Scope, refresh: () => void) {
  const targets = creations(scope);
  const [target, setTarget] = useState<Creation>();
  const [drafts, setDrafts] = useState<Record<string, { title: string; review: boolean }>>({});
  const key = target && draftKey(target);
  const draft = key === undefined ? undefined : drafts[key];

  function update(title: string) {
    if (key === undefined) return;
    setDrafts((current) => ({
      ...current,
      [key]: { title, review: Boolean(current[key]?.review) },
    }));
  }

  function close(keep: boolean) {
    setTarget(undefined);
    refresh();
    setDrafts((current) => {
      if (key === undefined) return current;
      if (keep && draft) return { ...current, [key]: { ...draft, review: true } };
      const next = { ...current };
      delete next[key];
      return next;
    });
  }

  function reviewTitle(next: Creation, title: string) {
    if (target || drafts[draftKey(next)]) return false;
    setDrafts((current) => ({ ...current, [draftKey(next)]: { title, review: false } }));
    setTarget(next);
    return true;
  }

  return {
    targets,
    target,
    show: setTarget,
    /** The draft whose save was never confirmed. */
    unconfirmed: targets.find((item) => drafts[draftKey(item)]?.review),
    drafted: targets.some((item) => drafts[draftKey(item)]),
    reviewTitle,
    draft: draft?.title ?? "",
    review: Boolean(draft?.review),
    update,
    close,
  };
}

/** Floats above the navigation on a phone. */
export function AddButton({
  add: { targets, unconfirmed, show },
  ready,
}: {
  add: Pick<ReturnType<typeof useQuickAdd>, "targets" | "unconfirmed" | "show">;
  ready: boolean;
}) {
  const [menu, setMenu] = useState(false);
  if (!targets.length) return null;
  const single = unconfirmed ?? (targets.length === 1 ? targets[0] : undefined);
  return (
    <>
      <button
        type="button"
        className="primary floating-add"
        disabled={!ready}
        aria-label={single && !unconfirmed ? `New ${single.kind}` : undefined}
        aria-expanded={single ? undefined : menu}
        onClick={() => (single ? show(single) : setMenu(!menu))}
      >
        <Plus size={16} aria-hidden />
        {unconfirmed ? `Review ${unconfirmed.kind} Draft` : "New"}
      </button>
      {menu && !single && ready && (
        <NewMenu
          kinds={targets.map(({ kind }) => kind)}
          add={(kind) => {
            setMenu(false);
            show(targets.find((item) => item.kind === kind));
          }}
        />
      )}
    </>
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
  created: (target: Creation, id: string) => void;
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
  created,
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
      const id = await create(account, target, title);
      if (!pending.current) return;
      close(false);
      created(target, id);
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
