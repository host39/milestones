import { type RoadmapTaskDto, type TaskDto, taskSchema, type ViewDto } from "@milestones/contracts";
import { ApiError } from "@web/api/errors";
import { patchTask, setRoadmapTaskDates } from "@web/api/planning";
import { ConnectionStatus, type PlanningWriteAccess } from "@web/planning/connection";
import { unauthorized, type usePlanning } from "@web/planning/data";
import { taskPriority, taskStatus } from "@web/planning/lists";
import { Modal } from "@web/workspace/controls";
import { type FormEvent, useEffect, useRef, useState } from "react";

export type TaskEdit = {
  initial: TaskDto;
  roadmap?: { view: ViewDto; dates: Pick<RoadmapTaskDto, "start" | "end"> };
  failure?: { changes: Partial<Draft>; error: unknown };
};

type Props = TaskEdit & {
  close: () => void;
  refresh: ReturnType<typeof usePlanning>["refresh"];
  expire: () => void;
  writeAccess: PlanningWriteAccess;
};

const fields = ["title", "status", "priority", "start", "end"] as const;
type Field = (typeof fields)[number];
type Draft = Pick<TaskDto, Field>;
const labels = {
  title: "Task title",
  status: "Status",
  priority: "Priority",
  start: "Start",
  end: "Due",
};
type State = "ready" | "saving" | "stale" | "refreshing" | "review" | "unavailable";

function display(task: TaskDto, field: Field) {
  if (field === "status") return taskStatus[task.status];
  if (field === "priority") return taskPriority[task.priority];
  return task[field] ?? "None";
}

function validate({ title, start, end }: Draft) {
  if (!taskSchema.shape.title.safeParse(title).success)
    return "Enter a title between 1 and 160 characters.";
  if (
    !taskSchema.shape.start.safeParse(start).success ||
    !taskSchema.shape.end.safeParse(end).success
  )
    return "Enter a valid date.";
  if (start && end && start > end) return "Due date must be on or after the start date.";
  return "";
}

function saveFailure(error: unknown) {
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

export function TaskEditor({
  initial,
  roadmap,
  failure,
  close,
  refresh,
  expire,
  writeAccess,
}: Props) {
  const [issue] = useState(() => failure && saveFailure(failure.error));
  const [task, setTask] = useState(initial);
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
  const locked = busy || Boolean(availability) || ["stale", "unavailable"].includes(state);
  const values = { ...draft, title: draft.title.trim() };
  const current = { ...task, ...source?.dates };
  const changed = fields.filter((field) => values[field] !== current[field]);
  const patch = Object.fromEntries(changed.map((field) => [field, values[field]]));

  function update<Key extends Field>(field: Key, value: Draft[Key]) {
    setDraft({ ...draft, [field]: value });
    setError("");
  }

  function updateDate(field: "start" | "end", value: string | null) {
    const start = source?.view.roadmapStartFieldId;
    if (start && start === source?.view.roadmapEndFieldId) {
      setDraft({ ...draft, start: value, end: value });
      setError("");
    } else update(field, value);
  }

  async function reload() {
    if (availability) return;
    setState("refreshing");
    setError("");
    const data = await refresh();
    if (!data) {
      setState("stale");
      setError("Couldn’t refresh the task. Try again.");
      return;
    }
    const row = data.roadmapTasks?.find((item) => item.task.id === task.id);
    const latest = source ? row?.task : data.tasks.find((item) => item.id === task.id);
    if (!latest || data.project?.archived) {
      setState("unavailable");
      setError("This task is no longer available to edit.");
      return;
    }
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

  function failed(error: unknown) {
    if (unauthorized(error)) return expire();
    const failure = saveFailure(error);
    setState(failure.state);
    setError(failure.message);
  }

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (locked || pending.current || !changed.length || !canWrite()) return;
    const issue = validate(values);
    if (issue) return setError(issue);
    const request = new AbortController();
    pending.current = request;
    setState("saving");
    setError("");
    try {
      if (source) {
        const { start, end } = values;
        await setRoadmapTaskDates(source.view, task, { start, end }, request.signal);
      } else {
        await patchTask(task, patch, request.signal);
      }
      if (request.signal.aborted) return;
      close();
      void refresh();
    } catch (error) {
      if (!request.signal.aborted) failed(error);
    } finally {
      pending.current = null;
    }
  }

  return (
    <Modal
      title={source ? "Roadmap Dates" : "Task Details"}
      variant="task-editor"
      close={() => {
        if (!busy) close();
      }}
    >
      <form className="dialog-form" onSubmit={submit}>
        <ConnectionStatus availability={availability} />
        <fieldset disabled={locked}>
          <input
            aria-label={labels.title}
            className="task-title"
            required
            readOnly={Boolean(source)}
            value={draft.title}
            onChange={(event) => update("title", event.currentTarget.value)}
          />
          {!source && (
            <>
              <label>
                Status
                <select
                  value={draft.status}
                  onChange={(event) =>
                    update("status", taskSchema.shape.status.parse(event.currentTarget.value))
                  }
                >
                  {Object.entries(taskStatus).map(([value, label]) => (
                    <option key={value} value={value}>
                      {label}
                    </option>
                  ))}
                </select>
              </label>
              <label>
                Priority
                <select
                  value={draft.priority}
                  onChange={(event) =>
                    update("priority", taskSchema.shape.priority.parse(event.currentTarget.value))
                  }
                >
                  {Object.entries(taskPriority).map(([value, label]) => (
                    <option key={value} value={value}>
                      {label}
                    </option>
                  ))}
                </select>
              </label>
            </>
          )}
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
        </fieldset>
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
          <button type="button" className="control" disabled={busy} onClick={close}>
            Cancel
          </button>
          {state === "stale" || state === "refreshing" ? (
            <button type="button" className="primary" disabled={busy} onClick={reload}>
              {busy ? "Refreshing…" : "Refresh"}
            </button>
          ) : (
            <button type="submit" className="primary" disabled={locked || !changed.length}>
              {busy ? "Saving…" : "Save Changes"}
            </button>
          )}
        </div>
      </form>
    </Modal>
  );
}
