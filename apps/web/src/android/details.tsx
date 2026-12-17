import { taskSchema } from "@milestones/contracts";
import {
  type Account,
  code,
  type DetailField,
  type Draft,
  detailFields,
  type Task,
  type TaskDetails,
  taskDetails,
} from "@web/android/api";
import { ConnectionStatus } from "@web/planning/connection";
import { taskPriority, taskStatus } from "@web/planning/lists";
import { TaskChoices } from "@web/planning/task-choices";
import { Modal } from "@web/workspace/controls";
import { type FormEvent, useEffect, useEffectEvent, useRef, useState } from "react";

const actions = {
  opening: undefined,
  ready: "Save Changes",
  saving: "Saving…",
  stale: "Refresh",
  refreshing: "Refreshing…",
  review: "Save Changes",
  missing: undefined,
};

function actionFor(state: keyof typeof actions, reconnected: boolean, locked: boolean) {
  return reconnected && !locked && state !== "opening" ? actions.stale : actions[state];
}

const labels = {
  title: "Task Title",
  description: "Description",
  priority: "Priority",
  status: "Status",
};

function display(task: TaskDetails, field: DetailField) {
  if (field === "status") return taskStatus[task.status];
  if (field === "priority") return taskPriority[task.priority];
  return task[field] || "None";
}

function validate(patch: Partial<Draft>) {
  if (patch.title !== undefined && !taskSchema.shape.title.safeParse(patch.title).success)
    return "Enter a title between 1 and 160 characters.";
  if (
    patch.description !== undefined &&
    !taskSchema.shape.description.safeParse(patch.description).success
  )
    return "Check the task description.";
  if (new TextEncoder().encode(JSON.stringify(patch)).length > 64 * 1024)
    return "Shorten the task description and try again.";
  return "";
}

function changes(task?: TaskDetails, draft?: Draft) {
  if (!task || !draft) return { changed: [], patch: {} };
  const values = {
    ...draft,
    title: draft.title.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, ""),
  };
  const changed = detailFields.filter((field) => values[field] !== task[field]);
  const patch: Partial<Draft> = Object.fromEntries(changed.map((field) => [field, values[field]]));
  return { changed, patch };
}

function Review({ task, changed }: { task: TaskDetails; changed: DetailField[] }) {
  return (
    <div role="status">
      {changed.length
        ? "Review your edits before saving. Current values on the server"
        : "Your edits are already saved."}
      {changed.map((field) => (
        <p key={field}>
          <strong>{labels[field]}</strong> {display(task, field)}
        </p>
      ))}
    </div>
  );
}

type Props = {
  account: Account;
  project: string;
  initial: Task;
  verified: boolean;
  network: { online: boolean };
  sessionError: (error: unknown) => boolean;
  close: () => void;
};

export function DetailsEditor({
  account,
  project,
  initial,
  verified,
  network,
  sessionError,
  close,
}: Props) {
  const [task, setTask] = useState<TaskDetails>();
  const [draft, setDraft] = useState<Draft>();
  const [state, setState] = useState<keyof typeof actions>("opening");
  const [error, setError] = useState("");
  const { online } = network;
  // A refresh that started before another disconnect cannot unlock this draft.
  const [checked, setChecked] = useState(network);
  const pending = useRef(false);

  const opening = state === "opening";
  const busy = state === "saving" || state === "refreshing";
  const reconnected = online && checked !== network;
  const refresh = opening || reconnected || state === "stale" || state === "refreshing";
  const { changed, patch } = changes(task, draft);
  const locked = !online || busy || state === "missing";
  const disabled = locked || (!refresh && changed.length === 0);
  const action = actionFor(state, reconnected, locked);

  function update<Field extends DetailField>(field: Field, value: Draft[Field]) {
    if (!draft) return;
    setDraft({ ...draft, [field]: value });
    setError("");
  }

  function cancel() {
    if (!pending.current || opening) close();
  }

  function failed(error: unknown) {
    if (sessionError(error) || !pending.current) return;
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

  function receive(latest: TaskDetails) {
    if (!pending.current) return;
    if (!refresh) return close();
    setChecked(network);
    setTask(latest);
    setDraft({ ...latest, ...patch });
    setState(task ? "review" : "ready");
  }

  function canSend() {
    return verified && !pending.current && !disabled && navigator.onLine && !document.hidden;
  }

  function onSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    void submit();
  }

  function begin() {
    pending.current = true;
    if (!opening) setState(refresh ? "refreshing" : "saving");
    setError("");
  }

  async function submit() {
    if (!canSend()) return;
    const issue = refresh ? "" : validate(patch);
    if (issue) return setError(issue);
    begin();
    try {
      receive(await taskDetails(account, project, task ?? initial, refresh ? undefined : patch));
    } catch (error) {
      failed(error);
    } finally {
      pending.current = false;
    }
  }

  const load = useEffectEvent(() => {
    if (!opening) return;
    if (!canSend() && !pending.current) setState("stale");
    else void submit();
  });
  useEffect(() => {
    if (!verified) return;
    const timer = window.setTimeout(load, 0);
    return () => window.clearTimeout(timer);
  }, [verified]);
  useEffect(
    () => () => {
      pending.current = false;
    },
    []
  );

  if (!verified) return null;
  return (
    <Modal title="Task Details" variant="task-editor" close={cancel}>
      <form className="dialog-form" onSubmit={onSubmit}>
        {!online && <ConnectionStatus availability={{ status: "offline" }} />}
        {opening && <p role="status">Loading…</p>}
        {draft && (
          <fieldset disabled={locked || refresh}>
            <input
              aria-label={labels.title}
              className="task-title"
              value={draft.title}
              onChange={(event) => update("title", event.currentTarget.value)}
            />
            <label htmlFor="task-description">Description</label>
            <textarea
              id="task-description"
              rows={4}
              value={draft.description}
              onChange={(event) => update("description", event.currentTarget.value)}
            />
            <TaskChoices draft={draft} update={update} />
          </fieldset>
        )}
        {error && <p role="alert">{error}</p>}
        {!reconnected && state === "review" && task && <Review task={task} changed={changed} />}
        <div className="form-actions">
          <button type="button" className="control" disabled={busy} onClick={cancel}>
            Cancel
          </button>
          {action && (
            <button type="submit" className="primary" disabled={disabled}>
              {action}
            </button>
          )}
        </div>
      </form>
    </Modal>
  );
}
