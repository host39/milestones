import { taskSchema } from "@milestones/contracts";
import {
  type Account,
  androidAssistant,
  code,
  type DetailField,
  detailFields,
  type Editable,
  type EditDraft,
  type EditTarget,
  editDetails,
} from "@web/android/api";
import { AndroidTaskTime } from "@web/android/taskies-time";
import type { TaskChangeDraft } from "@web/assistant/draft";
import { Assistant, type TaskChangeReview } from "@web/assistant/panel";
import { ConnectionStatus } from "@web/planning/connection";
import { taskPriority, taskStatus } from "@web/planning/lists";
import { TaskChoices } from "@web/planning/task-choices";
import { Modal } from "@web/workspace/controls";
import { formatDate } from "@web/workspace/model";
import { SquareCheck } from "lucide-react";
import {
  type FormEvent,
  useEffect,
  useEffectEvent,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";

const actions = {
  opening: undefined,
  ready: "Save Changes",
  saving: "Saving…",
  stale: "Refresh",
  refreshing: "Refreshing…",
  review: "Save Changes",
  missing: undefined,
};

type Verification = { network: { online: boolean }; verification?: Account };

function reverified(current: Verification, checked: Verification) {
  return (
    current.network.online &&
    (current.network !== checked.network || current.verification !== checked.verification)
  );
}

function actionFor(state: keyof typeof actions, reconnected: boolean, locked: boolean) {
  return reconnected && !locked && state !== "opening" ? actions.stale : actions[state];
}

const labels = {
  title: "Title",
  description: "Description",
  priority: "Priority",
  status: "Status",
};

function display(task: Editable, field: DetailField) {
  if (field === "status" && task.status) return taskStatus[task.status];
  if (field === "priority" && task.priority) return taskPriority[task.priority];
  return task[field] || "None";
}

function unfinished(task?: Editable) {
  return task?.status !== undefined && task.status !== "done";
}

function validate(patch: Partial<EditDraft>) {
  if (patch.title !== undefined && !taskSchema.shape.title.safeParse(patch.title).success)
    return "Enter a title between 1 and 160 characters.";
  if (
    patch.description !== undefined &&
    !taskSchema.shape.description.safeParse(patch.description).success
  )
    return "Check the description.";
  if (new TextEncoder().encode(JSON.stringify(patch)).length > 64 * 1024)
    return "Shorten the description and try again.";
  return "";
}

function changes(task?: Editable, draft?: EditDraft) {
  if (!task || !draft) return { changed: [], patch: {} };
  const values = {
    ...draft,
    title: draft.title.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, ""),
  };
  const changed = detailFields.filter((field) => values[field] !== task[field]);
  const patch: Partial<EditDraft> = Object.fromEntries(
    changed.map((field) => [field, values[field]])
  );
  return { changed, patch };
}

function Review({ task, changed }: { task: Editable; changed: DetailField[] }) {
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

function EditChoices({
  draft,
  update,
}: {
  draft: EditDraft;
  update: <Field extends DetailField>(field: Field, value: EditDraft[Field]) => void;
}) {
  const { status, priority } = draft;
  return status && priority ? <TaskChoices draft={{ status, priority }} update={update} /> : null;
}

function DueDate({ target }: { target: EditTarget }) {
  if (target.kind !== "Task" || !target.initial.end) return null;
  return (
    <dl className="detail-fields">
      <div>
        <dt>Due</dt>
        <dd>{formatDate(target.initial.end)}</dd>
      </div>
    </dl>
  );
}

function SaveButton({
  action,
  disabled,
  markDone,
}: {
  action?: string;
  disabled: boolean;
  markDone?: () => void;
}) {
  if (markDone)
    return (
      <button type="button" className="primary" onClick={markDone}>
        <SquareCheck size={16} aria-hidden /> Mark Done
      </button>
    );
  return (
    action && (
      <button type="submit" className="primary" disabled={disabled}>
        {action}
      </button>
    )
  );
}

type Props = {
  account: Account;
  target: EditTarget;
  verified: boolean;
  network: { online: boolean };
  sessionError: (error: unknown) => boolean;
  close: (latest?: Editable) => void;
};

export function DetailsEditor({ account, target, verified, network, sessionError, close }: Props) {
  const [task, setTask] = useState<Editable>();
  const [draft, setDraft] = useState<EditDraft>();
  const [state, setState] = useState<keyof typeof actions>("opening");
  const [error, setError] = useState("");
  const { online } = network;
  // A refresh that started before another disconnect cannot unlock this draft.
  const verification = target.kind === "Task" ? undefined : account;
  const [checked, setChecked] = useState({ network, verification });
  const name = target.kind.toLowerCase();
  const pending = useRef(false);
  const checkSession = useRef(sessionError);
  useLayoutEffect(() => {
    checkSession.current = sessionError;
  }, [sessionError]);

  const opening = state === "opening";
  const busy = state === "saving" || state === "refreshing";
  const reconnected = reverified({ network, verification }, checked);
  const refresh = opening || reconnected || state === "stale" || state === "refreshing";
  const { changed, patch } = changes(task, draft);
  const locked = !online || busy || state === "missing";
  const readOnly = locked || refresh;
  const disabled = locked || (!refresh && changed.length === 0);
  const action = actionFor(state, reconnected, locked);
  const canReviewTaskChange = !readOnly && !changed.length;
  const canMarkDone = canReviewTaskChange && state === "ready" && unfinished(task);

  function update<Field extends DetailField>(field: Field, value: EditDraft[Field]) {
    if (!draft) return;
    setDraft({ ...draft, [field]: value });
    setError("");
  }

  function reviewTaskChange(change: TaskChangeDraft) {
    if (!canReviewTaskChange || !draft || !canUseSession()) return false;
    setDraft({ ...draft, ...change });
    setState("review");
    setError("");
    return true;
  }

  function cancel() {
    if (!pending.current || opening) close(task);
  }

  function failed(error: unknown) {
    if (checkSession.current(error) || !pending.current) return;
    if (code(error) === "MISSING") {
      setState("missing");
      return setError(`This ${name} is no longer available.`);
    }
    setState("stale");
    if (refresh) return setError(`Couldn’t refresh the ${name}. Try again.`);
    setError(
      code(error) === "CONFLICT"
        ? `The ${name} changed. Refresh to review your edits.`
        : `Couldn’t confirm the save. Refresh to check the ${name}.`
    );
  }

  function receive(latest: Editable) {
    if (!pending.current) return;
    if (!refresh) return close(latest);
    setChecked({ network, verification });
    setTask(latest);
    setDraft({ ...latest, ...patch });
    setState(task ? "review" : "ready");
  }

  function canSend() {
    return !disabled && canUseSession();
  }

  function canUseSession() {
    return verified && !pending.current && navigator.onLine && !document.hidden;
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

  function markDone() {
    if (!canMarkDone || !draft || !canUseSession()) return;
    setDraft({ ...draft, status: "done" });
    void save({ status: "done" });
  }

  function submit() {
    if (canSend()) return save(patch);
  }

  async function save(patch: Partial<EditDraft>) {
    const issue = refresh ? "" : validate(patch);
    if (issue) return setError(issue);
    begin();
    try {
      receive(await editDetails(account, target, task, refresh ? undefined : patch));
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
    <Modal title={`${target.kind} Details`} variant="task-editor task-sheet" close={cancel}>
      <form className="dialog-form" onSubmit={onSubmit}>
        {!online && <ConnectionStatus availability={{ status: "offline" }} />}
        {opening && <p role="status">Loading…</p>}
        {draft && (
          <fieldset disabled={readOnly}>
            <input
              aria-label={`${target.kind} Title`}
              className="task-title"
              value={draft.title}
              onChange={(event) => update("title", event.currentTarget.value)}
            />
            <EditChoices draft={draft} update={update} />
            <DueDate target={target} />
            <label className="task-description">
              Description
              <textarea
                rows={4}
                value={draft.description}
                onChange={(event) => update("description", event.currentTarget.value)}
              />
            </label>
          </fieldset>
        )}
        {error && <p role="alert">{error}</p>}
        {!reconnected && state === "review" && task && <Review task={task} changed={changed} />}
        <div className="form-actions">
          <button type="button" className="control" disabled={busy} onClick={cancel}>
            Cancel
          </button>
          <SaveButton
            action={action}
            disabled={disabled}
            markDone={canMarkDone ? markDone : undefined}
          />
        </div>
      </form>
      <TaskSupplements
        account={account}
        target={target}
        task={task}
        enabled={!readOnly}
        review={canReviewTaskChange ? reviewTaskChange : undefined}
        sessionError={sessionError}
      />
    </Modal>
  );
}

function TaskSupplements({
  account,
  target,
  task,
  enabled,
  review,
  sessionError,
}: {
  account: Account;
  target: EditTarget;
  task?: Editable;
  enabled: boolean;
  review?: TaskChangeReview["apply"];
  sessionError: Props["sessionError"];
}) {
  const access = useMemo(() => androidAssistant(account), [account]);
  if (target.kind !== "Task" || !task) return null;
  return (
    <>
      {enabled && (
        <AndroidTaskTime
          key={JSON.stringify([account.origin, account.owner, target.project, task.id])}
          account={account}
          project={target.project}
          task={task.id}
          sessionError={sessionError}
        />
      )}
      <Assistant
        access={access}
        enabled={enabled}
        task={{
          id: task.id,
          title: task.title,
          projectId: target.project,
          parentTaskId: null,
        }}
        reviewTaskChange={
          review && task.status && task.priority
            ? {
                identity: JSON.stringify([
                  account.origin,
                  account.owner,
                  target.project,
                  task.id,
                  task.revision,
                ]),
                apply: review,
              }
            : undefined
        }
      />
    </>
  );
}
