import type { FieldDto, FieldImpactDto, ProjectDto, TaskDto } from "@milestones/contracts";
import { ApiError } from "@web/api/errors";
import { convertField, deleteField, fieldImpact } from "@web/api/fields";
import { getTask, PlanningDataError } from "@web/api/planning";
import { ConnectionStatus, type PlanningWriteAccess } from "@web/planning/connection";
import { readProjectFields, unauthorized, type usePlanning } from "@web/planning/data";
import { type FieldEdit, useFieldData } from "@web/planning/field-data";
import { FieldDefinition, Options } from "@web/planning/field-definition";
import { Iterations, Schedule } from "@web/planning/field-iterations";
import { TaskValue } from "@web/planning/task-value";
import { Modal } from "@web/workspace/controls";
import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState } from "react";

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
type Action = "delete" | "convert";
type Preview = { action: Action; field: FieldDto; impact?: FieldImpactDto };

const unavailable = "Couldn’t load the current fields. Refresh to try again.";
const unchecked = "Couldn’t check the field values. Refresh to try again.";
const unconfirmed = "Couldn’t confirm the change. Refresh to check the saved values.";

function failure(error: unknown, action?: Action, fallback = unconfirmed) {
  if (!(error instanceof ApiError)) return fallback;
  if (error.code === "PROJECT_ARCHIVED") return "This project is archived.";
  if ([404, 409, 412].includes(error.status))
    return "The field or task changed. Refresh to review the latest values.";
  switch (error.code) {
    case "OPTION_IN_USE":
      return "This option is in use. Reassign its tasks before removing it.";
    case "FIELD_IN_USE":
      return action === "delete"
        ? "This field is in use by a view. Remove the reference before deleting it."
        : "This option is in use by a view.";
    case "FIELD_CONVERSION_LIMIT":
      return "This field has too many stored values to convert.";
    case "ITERATION_OVERLAP":
      return "Iterations can’t overlap. Check the dates and duration.";
    case "ITERATION_COMPLETED":
      return "Completed iterations keep their dates.";
    case "ITERATION_END_IN_PAST":
      return "An active iteration must include today.";
  }
  if ([400, 422].includes(error.status) && fallback === unconfirmed) {
    if (action !== "convert") return "The server rejected this change. Check the field settings.";
    return "These text values couldn’t become options. Review the field values before trying again.";
  }
  return fallback;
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
  const [preview, setPreview] = useState<Preview>();
  const pending = useRef<AbortController | null>(null);
  const inspection = useRef<AbortController | null>(null);
  const actionButton = useRef<HTMLButtonElement | null>(null);
  const acknowledged = useRef(initial?.revision);
  const { availability, canWrite } = writeAccess;
  const blocked = !!availability || project.archived;
  useEffect(
    () => () => {
      pending.current?.abort();
      inspection.current?.abort();
    },
    []
  );
  const cancelPreview = useCallback(() => {
    inspection.current?.abort();
    inspection.current = null;
    setPreview(undefined);
  }, []);
  useEffect(() => {
    if (blocked) cancelPreview();
  }, [blocked, cancelPreview]);
  useLayoutEffect(() => {
    if (!preview) {
      if (!blocked && !error && !busy) actionButton.current?.focus();
      actionButton.current = null;
    }
  }, [preview, blocked, error, busy]);

  function dismiss() {
    if (pending.current) return;
    cancelPreview();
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

  function report(cause: unknown, message: string) {
    if (unauthorized(cause)) expire();
    else setError(message);
  }

  function ready() {
    return !pending.current && !blocked && canWrite();
  }

  const locked = blocked || Boolean(error);
  async function run(write?: Write, action?: Action) {
    if (!ready() || (write && error) || (preview && !action)) return;
    const request = new AbortController();
    pending.current = request;
    cancelPreview();
    setBusy(true);
    try {
      await apply(request.signal, write);
    } catch (cause) {
      if (!request.signal.aborted)
        report(cause, write ? failure(cause, action) : "Couldn’t refresh the fields. Try again.");
    } finally {
      pending.current = null;
      setBusy(false);
    }
  }

  async function inspect(action: Action, field: FieldDto, button: HTMLButtonElement) {
    if (!ready() || inspection.current || preview || error) return;
    const request = new AbortController();
    inspection.current = request;
    actionButton.current = button;
    setPreview({ action, field });
    try {
      const impact = await fieldImpact(field, request.signal);
      if (!request.signal.aborted) setPreview({ action, field, impact });
    } catch (cause) {
      if (request.signal.aborted) return;
      cancelPreview();
      report(cause, failure(cause, action, unchecked));
    } finally {
      if (inspection.current === request) inspection.current = null;
    }
  }

  function confirm() {
    if (!preview?.impact) return;
    const { action, field, impact } = preview;
    if (action === "delete")
      void run(async (signal) => {
        await deleteField(field, impact.taskCount, signal);
        return { fieldId: "" };
      }, action);
    else if (impact.conversionTasks) {
      const tasks = impact.conversionTasks;
      void run((signal) => convertField(field, tasks, signal), action);
    }
  }

  function failed(cause: unknown) {
    report(cause, unavailable);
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
          <fieldset disabled={busy || locked || Boolean(preview)}>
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
              inspect={inspect}
              restoreFocus={attempt > 0}
            />
          </fieldset>
        )}
        {preview && !blocked && (
          <FieldConfirmation preview={preview} cancel={cancelPreview} confirm={confirm} />
        )}
        {busy && <p role="status">Updating…</p>}
        {error && (
          <>
            <p role="alert">{error}</p>
            <button
              type="button"
              className="control"
              disabled={busy || blocked}
              ref={(button) => {
                if (!busy) button?.focus();
              }}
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

function FieldConfirmation({
  preview: { action, field, impact },
  cancel,
  confirm,
}: {
  preview: Preview;
  cancel: () => void;
  confirm: () => void;
}) {
  const cancelButton = useRef<HTMLButtonElement>(null);
  const description = useId();
  const deleting = action === "delete";
  const ready = impact && (deleting || impact.conversionTasks !== null);
  useLayoutEffect(() => cancelButton.current?.focus(), []);
  return (
    <div>
      <p id={description} role="status">
        {impact ? (
          <>
            {impact.taskCount === 1 ? "1 task has" : `${impact.taskCount} tasks have`} a value for
            {" “"}
            {field.title}
            {"”. "}
            {deleting
              ? "Deleting this field removes its values."
              : ready
                ? "Existing text values will become choices."
                : "This field has too many stored values to convert."}
          </>
        ) : (
          "Checking field values…"
        )}
      </p>
      <div className="form-actions">
        <button type="button" className="control" ref={cancelButton} onClick={cancel}>
          Cancel
        </button>
        {ready && (
          <button
            type="button"
            className="primary"
            aria-describedby={description}
            onClick={confirm}
          >
            {deleting ? "Confirm Deletion" : "Confirm Conversion"}
          </button>
        )}
      </div>
    </div>
  );
}

type Picker = Omit<FieldEdit, "field"> & {
  project: ProjectDto;
  task?: TaskDto;
  id: string;
  panel: Panel;
  select: (id: string) => void;
  switchPanel: (panel: Panel) => void;
  inspect: (action: Action, field: FieldDto, button: HTMLButtonElement) => void;
  restoreFocus: boolean;
};

function FieldPicker({
  project,
  task,
  id,
  panel,
  select,
  switchPanel,
  inspect,
  restoreFocus,
  ...edit
}: Picker) {
  const fields = useFieldData((signal) => readProjectFields(project.id, signal), edit.failed);
  const picker = useRef<HTMLSelectElement>(null);
  useLayoutEffect(() => {
    if (restoreFocus && fields) picker.current?.focus();
  }, [fields, restoreFocus]);
  if (!fields) return <p role="status">Loading fields…</p>;
  const field = fields.find((item) => item.id === id);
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
          ref={picker}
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
      {id && !field && <p role="status">This field is no longer available.</p>}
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
          panel={panels.includes(panel) ? panel : "Field"}
          full={fields.length >= 100}
        />
      </div>
      {!task && field && panel === "Field" && (
        <div className="field-tabs">
          {field.type === "text" && (
            <button
              type="button"
              className="control"
              onClick={(event) => inspect("convert", field, event.currentTarget)}
            >
              Convert to Single Select
            </button>
          )}
          <button
            type="button"
            className="control"
            onClick={(event) => inspect("delete", field, event.currentTarget)}
          >
            Delete Field
          </button>
        </div>
      )}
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
}: Omit<Picker, "id" | "select" | "switchPanel" | "inspect" | "restoreFocus"> & {
  field?: FieldDto;
  full: boolean;
}) {
  if (task) return field && <TaskValue {...edit} task={task} field={field} />;
  if (!field && full) return <p>Project limit of 100 fields reached.</p>;
  if (field) {
    if (panel === "Options") return <Options {...edit} field={field} />;
    if (panel === "Iterations") return <Iterations {...edit} field={field} />;
    if (panel === "Schedule") return <Schedule {...edit} field={field} />;
  }
  return <FieldDefinition field={field} project={project} save={edit.save} />;
}
