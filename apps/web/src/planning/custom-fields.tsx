import type { FieldDto, ProjectDto, TaskDto } from "@milestones/contracts";
import { ApiError } from "@web/api/errors";
import { getTask, PlanningDataError } from "@web/api/planning";
import { ConnectionStatus, type PlanningWriteAccess } from "@web/planning/connection";
import { readProjectFields, unauthorized, type usePlanning } from "@web/planning/data";
import { type FieldEdit, useFieldData } from "@web/planning/field-data";
import { FieldDefinition, Options } from "@web/planning/field-definition";
import { Iterations, Schedule } from "@web/planning/field-iterations";
import { TaskValue } from "@web/planning/task-value";
import { Modal } from "@web/workspace/controls";
import { useEffect, useRef, useState } from "react";

type Props = {
  project: ProjectDto;
  writeAccess: PlanningWriteAccess;
  close: () => void;
  refresh: ReturnType<typeof usePlanning>["refresh"];
  expire: () => void;
} & ({ task: TaskDto; back: (task: TaskDto) => void } | { task?: undefined; back?: undefined });

type Write = (
  signal: AbortSignal
) => Promise<{ fieldId: string }> | Promise<{ revision: string }> | Promise<void>;
export type SaveField = (write: Write) => void;
type Panel = "Field" | "Options" | "Iterations" | "Schedule";

const unavailable = "Couldn’t load the current fields. Refresh to try again.";

function failure(error: unknown) {
  if (error instanceof ApiError) {
    if ([404, 409, 412].includes(error.status))
      return "The field or task changed. Refresh to review the latest values.";
    if (error.code === "PROJECT_ARCHIVED") return "This project is archived.";
    if (error.code === "OPTION_IN_USE")
      return "This option is in use. Reassign its tasks before removing it.";
    if (error.code === "FIELD_IN_USE") return "This option is in use by a view.";
    if (error.code === "ITERATION_OVERLAP") return "Start after the last iteration.";
    if ([400, 422].includes(error.status))
      return "The server rejected this change. Check the field settings.";
  }
  return "Couldn’t confirm the change. Refresh to check the saved values.";
}

export function CustomFields({
  project,
  task: initial,
  writeAccess,
  close,
  back,
  refresh,
  expire,
}: Props) {
  const [task, setTask] = useState(initial);
  const [id, setId] = useState("");
  const [panel, setPanel] = useState<Panel>("Field");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const pending = useRef<AbortController | null>(null);
  const acknowledged = useRef(initial?.revision);
  const { availability, canWrite } = writeAccess;
  const blocked = !!availability || project.archived;
  useEffect(() => () => pending.current?.abort(), []);

  function dismiss() {
    if (pending.current) return;
    if (error) void refresh();
    if (task && back && !error) back(task);
    else close();
  }

  async function reload(signal: AbortSignal) {
    if (task) {
      const latest = await getTask(task, signal);
      if (signal.aborted) return;
      if (BigInt(latest.revision) < BigInt(acknowledged.current ?? task.revision))
        throw new PlanningDataError();
      acknowledged.current = latest.revision;
      setTask(latest);
    }
    const data = await refresh();
    if (signal.aborted) return;
    if (!data?.projects.some((item) => item.id === project.id && !item.archived))
      throw new PlanningDataError();
    setError("");
    setAttempt((count) => count + 1);
  }

  async function finish(signal: AbortSignal, revision: string) {
    if (!task || !back) throw new PlanningDataError();
    acknowledged.current = revision;
    const latest = await getTask(task, signal);
    if (signal.aborted) return;
    if (BigInt(latest.revision) < BigInt(revision)) throw new PlanningDataError();
    void refresh();
    back(latest);
  }

  async function apply(signal: AbortSignal, write?: Write) {
    const result = await write?.(signal);
    if (signal.aborted) return;
    if (result && "revision" in result) await finish(signal, result.revision);
    else {
      if (result) setId(result.fieldId);
      await reload(signal);
    }
  }

  const locked = blocked || Boolean(error);
  function report(cause: unknown, write?: Write) {
    if (unauthorized(cause)) return expire();
    setError(write ? failure(cause) : "Couldn’t refresh the fields. Try again.");
  }

  async function run(write?: Write) {
    if (pending.current || !canWrite() || blocked || (write && error)) return;
    const request = new AbortController();
    pending.current = request;
    setBusy(true);
    try {
      await apply(request.signal, write);
    } catch (cause) {
      if (!request.signal.aborted) report(cause, write);
    } finally {
      pending.current = null;
      setBusy(false);
    }
  }

  function failed(cause: unknown) {
    if (unauthorized(cause)) expire();
    else setError(unavailable);
  }

  return (
    <Modal
      title={task ? "Custom Fields" : "Project Fields"}
      variant="task-editor field-editor"
      close={dismiss}
    >
      <div className="dialog-form">
        <ConnectionStatus availability={availability} />
        {project.archived && <p role="alert">This project is archived.</p>}
        {task && <strong>{task.title}</strong>}
        {error !== unavailable && (
          <fieldset disabled={busy || locked}>
            <FieldPicker
              key={attempt}
              project={project}
              task={task}
              id={id}
              panel={panel}
              select={setId}
              switchPanel={setPanel}
              save={run}
              failed={failed}
            />
          </fieldset>
        )}
        {busy && <p role="status">Updating…</p>}
        {error && (
          <>
            <p role="alert">{error}</p>
            <button
              type="button"
              className="control"
              disabled={busy || blocked}
              onClick={() => run()}
            >
              Refresh
            </button>
          </>
        )}
        {task && !error && (
          <button type="button" className="control" disabled={busy} onClick={dismiss}>
            Back to Task
          </button>
        )}
      </div>
    </Modal>
  );
}

type Picker = Omit<FieldEdit, "field"> & {
  project: ProjectDto;
  task?: TaskDto;
  id: string;
  panel: Panel;
  select: (id: string) => void;
  switchPanel: (panel: Panel) => void;
};

function FieldPicker({ project, task, id, panel, select, switchPanel, ...edit }: Picker) {
  const fields = useFieldData((signal) => readProjectFields(project.id, signal), edit.failed);
  if (!fields) return <p role="status">Loading fields…</p>;
  const field = fields.find((item) => item.id === id);
  if (id && !field) return <p role="alert">This field is no longer available.</p>;
  const placeholder = task ? (fields.length ? "Choose a Field" : "No Custom Fields") : "New Field";
  const panels: Panel[] =
    field?.type === "singleSelect"
      ? ["Field", "Options"]
      : field?.type === "iteration"
        ? ["Field", "Iterations", "Schedule"]
        : [];
  return (
    <>
      <label>
        Field
        <select
          value={field?.id ?? ""}
          onChange={(event) => {
            select(event.currentTarget.value);
            switchPanel("Field");
          }}
        >
          <option value="">{placeholder}</option>
          {fields.map((item) => (
            <option key={item.id} value={item.id}>
              {item.title}
            </option>
          ))}
        </select>
      </label>
      {!task && panels.length > 0 && (
        <div className="field-tabs">
          {panels.map((name) => (
            <button
              className="control"
              key={name}
              type="button"
              aria-pressed={panel === name}
              onClick={() => switchPanel(name)}
            >
              {name}
            </button>
          ))}
        </div>
      )}
      <div key={id}>
        <Editor
          {...edit}
          project={project}
          task={task}
          field={field}
          panel={panel}
          full={fields.length >= 100}
        />
      </div>
    </>
  );
}

function Editor({
  field,
  project,
  task,
  panel,
  full,
  ...edit
}: Omit<Picker, "id" | "select" | "switchPanel"> & { field?: FieldDto; full: boolean }) {
  if (task) return field && <TaskValue {...edit} task={task} field={field} />;
  if (!field && full) return <p>Project limit of 100 fields reached.</p>;
  if (field) {
    if (panel === "Options") return <Options {...edit} field={field} />;
    if (panel === "Iterations") return <Iterations {...edit} field={field} />;
    if (panel === "Schedule") return <Schedule {...edit} field={field} />;
  }
  return <FieldDefinition field={field} project={project} save={edit.save} />;
}
