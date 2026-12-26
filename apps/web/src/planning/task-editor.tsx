import {
  type ProjectDto,
  type RoadmapTaskDto,
  type RoleDto,
  type TaskDto,
  taskDescriptionInputSchema,
  taskSchema,
  type ViewDto,
} from "@milestones/contracts";
import { ApiError } from "@web/api/errors";
import {
  createSubtask,
  deleteTask,
  getTask,
  patchTask,
  setRoadmapTaskDates,
} from "@web/api/planning";
import { canEdit } from "@web/api/sharing";
import type { AssistantAccess } from "@web/assistant/api";
import type { TaskChangeDraft } from "@web/assistant/draft";
import { Assistant } from "@web/assistant/panel";
import { ConnectionStatus, type PlanningWriteAccess } from "@web/planning/connection";
import { CustomFields } from "@web/planning/custom-fields";
import { unauthorized, type usePlanning } from "@web/planning/data";
import { taskPriority, taskStatus } from "@web/planning/lists";
import { MentionField } from "@web/planning/mentions";
import { AssigneePicker } from "@web/planning/people";
import { Subtasks } from "@web/planning/subtasks";
import { TaskActivity } from "@web/planning/task-activity";
import { TaskAppLinks } from "@web/planning/task-app-links";
import { TaskChoices } from "@web/planning/task-choices";
import { TaskComments, UnpostedComment } from "@web/planning/task-comments";
import { TaskDependencies } from "@web/planning/task-dependencies";
import { TaskFiles } from "@web/planning/task-files";
import { TaskLabels } from "@web/planning/task-labels";
import { TaskSection } from "@web/planning/task-section";
import { Modal } from "@web/workspace/controls";
import {
  type FormEvent,
  type Ref,
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";

export type TaskEdit = {
  initial: TaskDto;
  roadmap?: { view: ViewDto; dates: Pick<RoadmapTaskDto, "start" | "end"> };
  dependencies?: "dialog";
  predecessorId?: string;
  failure?: { changes: Partial<Draft>; error: unknown };
};

type Props = TaskEdit & {
  home: boolean;
  assistant: AssistantAccess;
  owner: string;
  close: () => void;
  refresh: ReturnType<typeof usePlanning>["refresh"];
  expire: () => void;
  writeAccess: PlanningWriteAccess;
  project?: ProjectDto;
  /** What this account may do in the project. */
  role: RoleDto;
};

const fields = ["title", "description", "status", "priority", "start", "end", "estimate"] as const;
type Field = (typeof fields)[number];
type Draft = Pick<TaskDto, Field>;
const labels = {
  title: "Task title",
  status: "Status",
  priority: "Priority",
  start: "Start",
  end: "Due",
  description: "Description",
  estimate: "Estimate",
};
type State =
  "ready" | "saving" | "stale" | "parent-stale" | "refreshing" | "review" | "unavailable";

function display(task: TaskDto, field: Field) {
  if (field === "status") return taskStatus[task.status];
  if (field === "priority") return taskPriority[task.priority];
  return String(task[field] ?? "") || "None";
}

function validate({ title, estimate, start, end }: Draft, description?: string) {
  if (!taskSchema.shape.title.safeParse(title).success)
    return "Enter a title between 1 and 160 characters.";
  if (
    !taskSchema.shape.start.safeParse(start).success ||
    !taskSchema.shape.end.safeParse(end).success
  )
    return "Enter a valid date.";
  if (!taskSchema.shape.estimate.safeParse(estimate).success)
    return "Enter an estimate between 0 and 100,000.";
  if (description !== undefined && !taskDescriptionInputSchema.safeParse(description).success)
    return "Use at most 64 KiB of UTF-8 text and remove any null characters.";
  if (start && end && start > end) return "Due date must be on or after the start date.";
  return "";
}

function saveFailure(error: unknown) {
  if (error instanceof ApiError && error.status === 413)
    return {
      state: "ready",
      message: "The update is too large. Shorten the text and try again.",
    } as const;
  if (error instanceof ApiError && [400, 422].includes(error.status))
    return { state: "ready", message: "Check the task details and try again." } as const;
  const message =
    error instanceof ApiError && [404, 409, 412].includes(error.status)
      ? "The task changed. Refresh to review your edits."
      : "Couldn’t confirm the save. Refresh to check the task.";
  return { state: "stale", message } as const;
}

function refreshedRoadmap(
  source: NonNullable<TaskEdit["roadmap"]>,
  view: ViewDto | undefined,
  row: RoadmapTaskDto
) {
  if (
    view?.id !== source.view.id ||
    view.roadmapStartFieldId !== source.view.roadmapStartFieldId ||
    view.roadmapEndFieldId !== source.view.roadmapEndFieldId
  )
    return undefined;
  return { view, dates: { start: row.start, end: row.end } };
}

function useTaskEditor({
  initial,
  owner,
  home,
  roadmap,
  failure,
  close,
  refresh,
  expire,
  writeAccess,
  project,
  role,
}: Props) {
  const [issue] = useState(() => failure && saveFailure(failure.error));
  const [task, setTask] = useState(initial);
  const [parent, setParent] = useState<TaskDto>();
  const [custom, setCustom] = useState(false);
  const [showSubtasks, setShowSubtasks] = useState(false);
  const [source, setSource] = useState(roadmap);
  const [draft, setDraft] = useState<Draft>(() => ({
    ...initial,
    ...roadmap?.dates,
    ...failure?.changes,
  }));
  const [state, setState] = useState<State>(issue?.state ?? "ready");
  const [error, setError] = useState<string>(issue?.message ?? "");
  const pending = useRef<AbortController | null>(null);
  useEffect(() => () => pending.current?.abort(), []);

  const busy = ["saving", "refreshing"].includes(state);
  const { availability, canWrite } = writeAccess;
  const archived = project?.id !== task.projectId || project.archived;
  const readOnly = !canEdit(role);
  const stale = state === "stale" || state === "parent-stale";
  const locked =
    custom ||
    archived ||
    readOnly ||
    busy ||
    Boolean(availability) ||
    stale ||
    state === "unavailable";
  const values = { ...draft, title: draft.title.trim() };
  const current = { ...task, ...source?.dates };
  const changed = fields.filter((field) => values[field] !== current[field]);
  const patch = Object.fromEntries(changed.map((field) => [field, values[field]]));
  const canSubmit = !locked && changed.length > 0;
  const canReviewTaskChange = !locked && !source && state === "ready" && changed.length === 0;
  const subtasksLocked = locked || fields.some((field) => draft[field] !== current[field]);

  function update<Key extends Field>(field: Key, value: Draft[Key]) {
    setDraft({ ...draft, [field]: value });
    setError("");
  }

  function reviewTaskChange(change: TaskChangeDraft) {
    if (!canReviewTaskChange || pending.current || !canWrite()) return false;
    setDraft({ ...draft, ...change });
    setState("review");
    setError("");
    return true;
  }

  const taskChangeReview = canReviewTaskChange
    ? {
        identity: JSON.stringify([
          owner,
          task.projectId,
          task.parentTaskId,
          task.id,
          task.revision,
        ]),
        apply: reviewTaskChange,
      }
    : undefined;

  function updateDate(field: "start" | "end", value: string | null) {
    const start = source?.view.roadmapStartFieldId;
    if (start && start === source?.view.roadmapEndFieldId) {
      setDraft({ ...draft, start: value, end: value });
      setError("");
    } else update(field, value);
  }

  function showTask(latest: TaskDto, state: State = "ready") {
    setTask(latest);
    setDraft(latest);
    setState(state);
    setError("");
  }

  function canChangeSubtasks() {
    return !subtasksLocked && !pending.current && canWrite();
  }

  async function openSubtask(child: TaskDto) {
    if (pending.current || (!readOnly && !canChangeSubtasks())) return;
    const request = new AbortController();
    pending.current = request;
    setState("refreshing");
    setError("");
    try {
      const latest = await getTask(child, request.signal);
      if (request.signal.aborted) return;
      if (!canWrite()) return setState("ready");
      setParent(task);
      showTask(latest);
    } catch (error) {
      if (request.signal.aborted) return;
      if (unauthorized(error)) return expire();
      setState("ready");
      setError("Couldn’t open the subtask. Try again.");
    } finally {
      pending.current = null;
    }
  }

  function back() {
    if (!parent) return close();
    showTask(parent);
    setParent(undefined);
  }

  async function restoreParent(snapshot: TaskDto, signal: AbortSignal) {
    try {
      const latest = await getTask(snapshot, signal);
      if (signal.aborted) return;
      setParent(undefined);
      showTask(latest);
      return true;
    } catch (error) {
      if (signal.aborted) return false;
      if (unauthorized(error)) {
        expire();
        return false;
      }
      setParent(undefined);
      showTask(snapshot, "parent-stale");
      setError("Couldn’t refresh the parent task. Refresh before making changes.");
      return false;
    }
  }

  async function addSubtask(title: string) {
    if (!canChangeSubtasks()) return false;
    const request = new AbortController();
    pending.current = request;
    setState("saving");
    setError("");
    try {
      await createSubtask(task, { title }, request.signal);
      if (request.signal.aborted) return false;
      if (await restoreParent(task, request.signal)) void refresh();
      return true;
    } catch (error) {
      if (!request.signal.aborted) failed(error, true);
      return false;
    } finally {
      pending.current = null;
    }
  }

  const unavailable = useCallback(() => {
    setState("unavailable");
    setError("This task is no longer available to edit.");
  }, []);

  function reloadFailed(error?: unknown) {
    if (unauthorized(error)) return expire();
    if (error instanceof ApiError && error.status === 404) return unavailable();
    setState(state === "parent-stale" ? "parent-stale" : "stale");
    setError("Couldn’t refresh the task. Try again.");
  }

  async function reloadScoped() {
    const request = new AbortController();
    pending.current = request;
    try {
      const latest = await getTask(task, request.signal);
      if (request.signal.aborted) return;
      setTask(latest);
      setDraft({ ...latest, ...patch });
      setState(state === "parent-stale" ? "ready" : "review");
    } catch (error) {
      if (!request.signal.aborted) reloadFailed(error);
    } finally {
      pending.current = null;
    }
  }

  function reviewView(data: NonNullable<ReturnType<typeof usePlanning>["data"]>) {
    const row = data.roadmapTasks?.find((item) => item.task.id === task.id);
    const latest = source ? row?.task : data.tasks.find((item) => item.id === task.id);
    if (!latest || data.project?.archived) return unavailable();
    const next = source && row ? refreshedRoadmap(source, data.view, row) : undefined;
    if (source && !next) {
      setState("unavailable");
      setError("The Roadmap date sources changed. Reopen the editor to review the dates.");
      return;
    }
    setTask(latest);
    setSource(next);
    setDraft({ ...latest, ...next?.dates, ...patch });
    setState("review");
  }

  async function reload() {
    if (availability || pending.current) return;
    setState("refreshing");
    setError("");
    if (!home && (task.parentTaskId !== null || state === "parent-stale")) return reloadScoped();
    const data = await refresh();
    if (!data) return reloadFailed();
    if (!home) return reviewView(data);

    // A changed due date can move this task off the displayed Home page.
    const current = data.projects.find((item) => item.id === task.projectId);
    return current && !current.archived ? reloadScoped() : unavailable();
  }

  function failed(error: unknown, parentToken = false) {
    if (unauthorized(error)) return expire();
    const failure = saveFailure(error);
    setState(parentToken && failure.state === "stale" ? "parent-stale" : failure.state);
    setError(failure.message);
  }

  async function remove() {
    if (locked || pending.current || !canWrite()) return;
    const request = new AbortController();
    pending.current = request;
    setState("saving");
    setError("");
    try {
      await deleteTask(task, request.signal);
      await finish(request.signal);
    } catch (error) {
      if (!request.signal.aborted) failed(error);
    } finally {
      pending.current = null;
    }
  }

  function beginLinkChange(request: AbortController) {
    if (!canChangeSubtasks()) return false;
    pending.current = request;
    setState("saving");
    setError("");
    return true;
  }

  function finishLinkChange(
    request: AbortController,
    result: { task: TaskDto } | { error: unknown }
  ) {
    if (pending.current !== request) return;
    pending.current = null;
    if (request.signal.aborted) return;
    if ("error" in result) {
      failed(result.error);
      return;
    }
    showTask(result.task);
    void refresh();
  }

  async function saveTask(signal: AbortSignal) {
    if (source) {
      const { start, end } = values;
      await setRoadmapTaskDates(source.view, task, { start, end }, signal);
    } else await patchTask(task, patch, signal);
  }

  async function finish(signal: AbortSignal) {
    if (signal.aborted) return;
    if (parent) {
      if (await restoreParent(parent, signal)) void refresh();
    } else {
      close();
      void refresh();
    }
  }

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!canSubmit || pending.current || !canWrite()) return;
    const description = !source && changed.includes("description") ? values.description : undefined;
    const issue = validate(values, description);
    if (issue) return setError(issue);
    const request = new AbortController();
    pending.current = request;
    setState("saving");
    setError("");
    try {
      await saveTask(request.signal);
      await finish(request.signal);
    } catch (error) {
      if (!request.signal.aborted) failed(error);
    } finally {
      pending.current = null;
    }
  }

  return {
    custom,
    setCustom,
    showTask,
    task,
    source,
    draft,
    current,
    changed,
    state,
    error,
    availability,
    stale,
    locked,
    readOnly,
    busy,
    canSubmit,
    taskChangeReview,
    subtasksLocked,
    showSubtasks,
    setShowSubtasks,
    back,
    update,
    updateDate,
    addSubtask,
    openSubtask,
    beginLinkChange,
    finishLinkChange,
    unavailable,
    reload,
    remove,
    submit,
  };
}

function editorTitle(task: TaskDto, dates: boolean) {
  if (dates) return "Roadmap Dates";
  return task.parentTaskId === null ? "Task Details" : "Subtask Details";
}

export function TaskEditor(props: Props) {
  const { dependencies, initial, project, close, writeAccess, expire, refresh } = props;
  if (dependencies === "dialog") {
    return (
      <Modal title={`Predecessors for ${initial.title}`} variant="small-dialog" close={close}>
        <TaskDependencies
          task={initial}
          predecessorId={props.predecessorId}
          locked={project?.id !== initial.projectId || project.archived}
          expanded
          access={writeAccess}
          refresh={refresh}
          expire={expire}
        />
      </Modal>
    );
  }
  return <EditTask {...props} />;
}

function EditTask(props: Props) {
  const { close, expire, role } = props;
  const owns = role === "owner";
  const {
    custom,
    setCustom,
    showTask,
    task,
    source,
    draft,
    current,
    changed,
    state,
    error,
    availability,
    stale,
    locked,
    readOnly,
    busy,
    canSubmit,
    taskChangeReview,
    subtasksLocked,
    showSubtasks,
    setShowSubtasks,
    back,
    update,
    updateDate,
    addSubtask,
    openSubtask,
    beginLinkChange,
    finishLinkChange,
    unavailable,
    reload,
    remove,
    submit,
  } = useTaskEditor(props);
  const activeTask = useRef(task.id);
  const titleField = useRef<HTMLInputElement>(null);
  const cancel = useRef<HTMLButtonElement>(null);
  useLayoutEffect(() => {
    if (activeTask.current === task.id) return;
    activeTask.current = task.id;
    (locked ? cancel.current : titleField.current)?.focus();
  }, [locked, task.id]);

  return (
    <>
      <Modal
        title={editorTitle(task, Boolean(source))}
        variant="task-editor"
        close={() => {
          if (!busy) close();
        }}
      >
        <form className="dialog-form" onSubmit={submit}>
          <ConnectionStatus availability={availability} />
          <TaskFields
            titleField={titleField}
            draft={draft}
            locked={locked}
            dateOnly={Boolean(source)}
            project={task.projectId}
            owner={props.owner}
            update={update}
            updateDate={updateDate}
          />
          {error && <p role="alert">{error}</p>}
          {state === "review" && (
            <div role="status">
              {changed.length
                ? "Review your edits before saving. Current values on the server"
                : "Your edits are already saved."}
              {changed.map((field) => (
                <p key={field}>
                  <strong>{labels[field]}</strong> {display(current, field)}
                </p>
              ))}
            </div>
          )}
          <div className="form-actions">
            <button ref={cancel} type="button" className="control" disabled={busy} onClick={back}>
              {readOnly ? "Close" : "Cancel"}
            </button>
            {readOnly ? null : stale || state === "refreshing" ? (
              <button type="button" className="primary" disabled={busy} onClick={reload}>
                {busy ? "Refreshing…" : "Refresh"}
              </button>
            ) : (
              <button type="submit" className="primary" disabled={!canSubmit}>
                {busy ? "Saving…" : "Save Changes"}
              </button>
            )}
          </div>
        </form>
        <Assistant
          access={props.assistant}
          enabled={!availability && !source && owns}
          task={task}
          reviewTaskChange={taskChangeReview}
        />
        {!source && owns && (
          <TaskAppLinks
            key={JSON.stringify([props.owner, task.id])}
            task={task}
            owner={props.owner}
            online={!availability}
            locked={subtasksLocked}
            expire={expire}
            reloadTask={reload}
            begin={beginLinkChange}
            finish={finishLinkChange}
          />
        )}
        {!source && !availability && (
          <AssigneePicker
            key={`${task.id}:assignees`}
            task={task}
            owner={props.owner}
            locked={subtasksLocked}
            expire={expire}
            begin={beginLinkChange}
            finish={finishLinkChange}
          />
        )}
        {!source && task.parentTaskId === null && (
          <>
            <CommentSection
              key={JSON.stringify([props.owner, task.projectId, task.id])}
              owner={props.owner}
              owns={owns}
              task={task}
              online={!availability}
              canPost={!locked && props.writeAccess.canWrite()}
              lost={state === "unavailable"}
              unavailable={unavailable}
              expire={expire}
            />
            {!readOnly && (
              <div className="field-entry">
                <button
                  className="control"
                  type="button"
                  disabled={subtasksLocked}
                  onClick={() => setCustom(true)}
                >
                  Custom Fields
                </button>
              </div>
            )}
            <TaskDependencies
              key={task.id}
              task={task}
              locked={!owns || subtasksLocked || changed.length > 0}
              access={props.writeAccess}
              expire={expire}
              refresh={props.refresh}
            />
            <details
              className="dialog-form"
              open={showSubtasks}
              onToggle={(event) => setShowSubtasks(event.currentTarget.open)}
            >
              <summary>Subtasks</summary>
              <Subtasks
                parent={task}
                online={!availability}
                open={showSubtasks}
                locked={subtasksLocked}
                readOnly={readOnly}
                expire={expire}
                edit={openSubtask}
                create={addSubtask}
              />
            </details>
          </>
        )}
        {!source && (
          <TaskExtras
            key={`${task.id}:extras`}
            task={task}
            owner={props.owner}
            online={!availability}
            locked={locked}
            canDelete={!subtasksLocked}
            readOnly={readOnly}
            changed={() => void props.refresh()}
            remove={() => void remove()}
            expire={expire}
          />
        )}
      </Modal>
      {custom && props.project && (
        <CustomFields
          project={props.project}
          task={task}
          writeAccess={props.writeAccess}
          refresh={props.refresh}
          expire={expire}
          close={close}
          back={(latest) => {
            setCustom(false);
            showTask(latest);
          }}
        />
      )}
    </>
  );
}

function TaskExtras({
  task,
  owner,
  online,
  locked,
  canDelete,
  readOnly,
  changed,
  remove,
  expire,
}: {
  task: TaskDto;
  owner: string;
  online: boolean;
  locked: boolean;
  canDelete: boolean;
  readOnly: boolean;
  changed: () => void;
  remove: () => void;
  expire: () => void;
}) {
  const [confirming, setConfirming] = useState(false);
  const kind = task.parentTaskId === null ? "Task" : "Subtask";
  const shared = { task, owner, locked, expire };
  return (
    <>
      <TaskSection title="Labels" online={online}>
        <TaskLabels {...shared} changed={changed} />
      </TaskSection>
      <TaskSection title="Files" online={online}>
        <TaskFiles {...shared} />
      </TaskSection>
      <TaskSection title="Activity" online={online}>
        <TaskActivity task={task} owner={owner} expire={expire} />
      </TaskSection>
      <div className="form-actions task-delete" hidden={readOnly}>
        {confirming ? (
          <>
            <button type="button" className="control" onClick={() => setConfirming(false)}>
              Keep {kind}
            </button>
            <button type="button" className="danger" disabled={!canDelete} onClick={remove}>
              Confirm Delete
            </button>
          </>
        ) : (
          <button
            type="button"
            className="text-button danger-text"
            disabled={!canDelete}
            onClick={() => setConfirming(true)}
          >
            Delete {kind}
          </button>
        )}
      </div>
    </>
  );
}

function CommentSection({
  owner,
  owns,
  task,
  online,
  canPost,
  lost,
  unavailable,
  expire,
}: {
  owner: string;
  owns: boolean;
  task: TaskDto;
  online: boolean;
  canPost: boolean;
  lost: boolean;
  unavailable: () => void;
  expire: () => void;
}) {
  const [open, setOpen] = useState(false);
  const [body, setBody] = useState("");
  return (
    <details className="dialog-form" onToggle={(event) => setOpen(event.currentTarget.open)}>
      <summary>Comments</summary>
      {open && (lost || !online) && (
        <>
          <p>{lost ? "Comments are unavailable." : "Reconnect to view comments."}</p>
          {body && <UnpostedComment body={body} />}
        </>
      )}
      {open && online && !lost && (
        <TaskComments
          owner={owner}
          owns={owns}
          project={task.projectId}
          task={task.id}
          canPost={canPost}
          body={body}
          setBody={setBody}
          unavailable={unavailable}
          expire={expire}
        />
      )}
    </details>
  );
}

function TaskFields({
  titleField,
  draft,
  locked,
  dateOnly,
  project,
  owner,
  update,
  updateDate,
}: {
  titleField: Ref<HTMLInputElement>;
  draft: Draft;
  locked: boolean;
  dateOnly: boolean;
  project: string;
  owner: string;
  update: <Key extends Field>(field: Key, value: Draft[Key]) => void;
  updateDate: (field: "start" | "end", value: string | null) => void;
}) {
  return (
    <fieldset disabled={locked}>
      <input
        ref={titleField}
        aria-label={labels.title}
        className="task-title"
        required
        readOnly={dateOnly}
        value={draft.title}
        onChange={(event) => update("title", event.currentTarget.value)}
      />
      {!dateOnly && <TaskChoices draft={draft} update={update} />}
      {(["start", "end"] as const).map((field) => (
        <label key={field}>
          {labels[field]}
          <input
            type="date"
            value={draft[field] ?? ""}
            onChange={(event) => updateDate(field, event.currentTarget.value || null)}
          />
        </label>
      ))}
      {!dateOnly && (
        <>
          <label>
            {labels.estimate}
            <input
              type="number"
              min={0}
              max={100_000}
              step="any"
              value={draft.estimate ?? ""}
              onChange={(event) => {
                const value = event.currentTarget.valueAsNumber;
                update("estimate", Number.isNaN(value) ? null : value);
              }}
            />
          </label>
          <MentionField
            className="task-description"
            label={labels.description}
            value={draft.description}
            change={(value) => update("description", value)}
            rows={4}
            project={project}
            owner={owner}
          />
        </>
      )}
    </fieldset>
  );
}
