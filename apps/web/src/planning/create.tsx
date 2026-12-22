import {
  createGoalRequestSchema,
  createViewRequestSchema,
  type GoalDto,
  type PriorityDto,
  type ProjectDto,
  type TaskStatusDto,
} from "@milestones/contracts";
import { ApiError } from "@web/api/errors";
import {
  createGoal,
  createProject,
  createTask,
  PlanningProjectArchivedError,
} from "@web/api/planning";
import { ConnectionStatus, type PlanningWriteAccess } from "@web/planning/connection";
import { unauthorized } from "@web/planning/data";
import { taskPriority, taskStatus } from "@web/planning/lists";
import { ViewLayoutField } from "@web/planning/view-layout";
import { planningProjectUrl } from "@web/planning/view-path";
import { Modal } from "@web/workspace/controls";
import { goalUrl } from "@web/workspace/navigation";
import { type FormEvent, useEffect, useRef, useState } from "react";

export type Kind = "Goal" | "Project" | "Task";
export type TaskGroup = { status: TaskStatusDto } | { priority: PriorityDto };

type Props = {
  kind: Kind;
  initialTitle?: string;
  taskGroup?: TaskGroup;
  goals: GoalDto[];
  goal?: GoalDto;
  projects: ProjectDto[];
  project?: ProjectDto;
  close: () => void;
  saved: (path?: string) => void;
  expire: () => void;
  refresh: () => void;
  writeAccess: PlanningWriteAccess;
};

function failure(error: unknown) {
  if (
    error instanceof PlanningProjectArchivedError ||
    (error instanceof ApiError && [404, 409, 412].includes(error.status))
  )
    return "The workspace changed. Refresh before trying again.";
  if (error instanceof ApiError && error.status === 400) return "Check the name and try again.";
  return "Couldn’t confirm the save. Refresh and check for the item before trying again.";
}

export function Create({
  kind,
  initialTitle,
  taskGroup,
  goals,
  goal,
  projects,
  project,
  close,
  saved,
  expire,
  refresh,
  writeAccess,
}: Props) {
  const pending = useRef<AbortController | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const [stale, setStale] = useState(false);
  const { availability, canWrite } = writeAccess;
  const disabled = saving || stale || Boolean(availability);
  useEffect(() => () => pending.current?.abort(), []);

  async function save(title: string, form: FormData, signal: AbortSignal) {
    if (kind === "Goal") {
      const created = await createGoal({ title }, signal);
      return goalUrl(created.id);
    }
    if (kind === "Project") {
      const goalId = String(form.get("goal") ?? "") || null;
      const initialLayout = createViewRequestSchema.shape.layout.parse(form.get("layout"));
      const created = await createProject({ title, goalId, initialLayout }, signal);
      return planningProjectUrl(created.id);
    }
    await createTask(project?.id ?? String(form.get("project")), { title, ...taskGroup }, signal);
  }

  function failed(error: unknown) {
    if (unauthorized(error)) return expire();
    setError(failure(error));
    setStale(!(error instanceof ApiError && error.status === 400));
  }

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (pending.current || stale || !canWrite()) return;
    const form = new FormData(event.currentTarget);
    const title = String(form.get("title")).trim();
    if (!createGoalRequestSchema.shape.title.safeParse(title).success) {
      setError("Enter a name between 1 and 160 characters.");
      return;
    }
    const request = new AbortController();
    pending.current = request;
    setSaving(true);
    setError("");
    try {
      const path = await save(title, form, request.signal);
      if (!request.signal.aborted) saved(path);
    } catch (error) {
      if (!request.signal.aborted) failed(error);
    } finally {
      pending.current = null;
      setSaving(false);
    }
  }

  return (
    <Modal
      title={`New ${kind}`}
      variant="small-dialog"
      close={() => {
        if (!saving) close();
      }}
    >
      <form className="dialog-form" onSubmit={submit}>
        <ConnectionStatus availability={availability} />
        <label>
          {kind} Name
          <input name="title" defaultValue={initialTitle} required disabled={disabled} />
        </label>
        {kind === "Task" && !project && (
          <label>
            Project
            <select name="project" defaultValue="" required disabled={disabled}>
              <option value="">Choose a Project</option>
              {projects
                .filter((item) => !item.archived)
                .map((item) => (
                  <option key={item.id} value={item.id}>
                    {item.title}
                  </option>
                ))}
            </select>
          </label>
        )}
        {kind === "Task" && taskGroup && <TaskGroupField group={taskGroup} />}
        {kind === "Project" && goals.length > 0 && (
          <label>
            Goal
            <select name="goal" defaultValue={goal?.id ?? ""} disabled={disabled}>
              <option value="">No Goal</option>
              {goals.map((item) => (
                <option key={item.id} value={item.id}>
                  {item.title}
                </option>
              ))}
            </select>
          </label>
        )}
        {kind === "Project" && <ViewLayoutField label="Initial View" disabled={disabled} />}
        {error && <p role="alert">{error}</p>}
        <div className="form-actions">
          <button type="button" className="control" disabled={saving} onClick={close}>
            Cancel
          </button>
          {stale && (
            <button
              type="button"
              className="control"
              onClick={refresh}
              disabled={Boolean(availability)}
            >
              Refresh
            </button>
          )}
          <button type="submit" className="primary" disabled={disabled}>
            {saving ? "Saving…" : `Create ${kind}`}
          </button>
        </div>
      </form>
    </Modal>
  );
}

function TaskGroupField({ group }: { group: TaskGroup }) {
  const [field, value] =
    "status" in group
      ? ["Status", taskStatus[group.status]]
      : ["Priority", taskPriority[group.priority]];
  return (
    <label>
      {field}
      <input value={value} readOnly />
    </label>
  );
}
