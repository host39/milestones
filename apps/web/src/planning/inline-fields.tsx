import type { FieldDto, FieldValueDto, TaskDto, ViewDto } from "@milestones/contracts";
import { ApiError } from "@web/api/errors";
import { PlanningDataError } from "@web/api/planning";
import { ConnectionStatus, type PlanningWriteAccess } from "@web/planning/connection";
import { readProjectFields, unauthorized, type usePlanning } from "@web/planning/data";
import { readTaskValue, TaskValueForm } from "@web/planning/task-value";
import { List as Fields } from "lucide-react";
import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";

export type InlineAccess = {
  writeAccess: PlanningWriteAccess;
  changeFieldValue: ReturnType<typeof usePlanning>["changeFieldValue"];
  refresh: ReturnType<typeof usePlanning>["refresh"];
  expire: () => void;
};

type Value = Awaited<ReturnType<typeof readTaskValue>>;
type Draft = { type: FieldDto["type"]; value: string; label: string };
type Session = {
  view: ViewDto;
  task: TaskDto;
  fields?: FieldDto[];
  fieldId?: string;
  data?: Value;
  draft?: Draft;
  error?: string;
  revision?: string;
  review?: boolean;
};

const stale = "The field or task changed. Refresh to review the latest value.";
const unconfirmed = "Couldn’t confirm the update. Refresh to check the saved value.";
const unavailable = "This task is no longer available to edit here.";

function displayValue(value: string, data?: Value) {
  return data?.options?.find((option) => option.id === value)?.name ?? value;
}

export function useInlineFields({
  view,
  tasks,
  archived,
  disabled,
  writeAccess,
  changeFieldValue,
  refresh,
  expire,
}: InlineAccess & { view: ViewDto; tasks: TaskDto[]; archived: boolean; disabled: boolean }) {
  const [session, setSession] = useState<Session>();
  const [operation, setOperation] = useState<"saving" | "refreshing">();
  const reads = useRef<AbortController | null>(null);
  const running = useRef(false);
  const [returnFocus, setReturnFocus] = useState<string>();
  const group = useRef<HTMLFieldSetElement>(null);
  const id = useId();
  const { availability, canWrite } = writeAccess;
  const current = session && tasks.find((task) => task.id === session.task.id);
  const field = session?.fields?.find((item) => item.id === session.fieldId);
  const draft = session?.draft;
  const options = session?.data?.options;
  const compatible =
    draft &&
    field?.type === draft.type &&
    (!options || options.some((option) => option.id === draft.value));
  const gone = Boolean(session && (archived || !current || view.layout === "roadmap"));
  const changed =
    session &&
    (current?.revision !== session.task.revision || view.revision !== session.view.revision);
  const error = session?.error ?? (changed ? stale : undefined);

  useEffect(() => () => reads.current?.abort(), []);
  useLayoutEffect(() => {
    if (session || !returnFocus) return;
    if (document.activeElement === document.body) {
      const button = document.querySelector<HTMLButtonElement>(
        `[data-inline-trigger="${CSS.escape(returnFocus)}"]:enabled`
      );
      (button ?? document.getElementById("workspace-content"))?.focus();
    }
    setReturnFocus(undefined);
  }, [returnFocus, session]);

  function dismiss(task: TaskDto) {
    reads.current?.abort();
    if (group.current?.contains(document.activeElement) || document.activeElement === document.body)
      setReturnFocus(task.id);
    setSession(undefined);
  }

  async function read(
    next: Session,
    load: (signal: AbortSignal) => Promise<Session>,
    message: string
  ) {
    reads.current?.abort();
    const request = new AbortController();
    reads.current = request;
    const signal = AbortSignal.any([request.signal, AbortSignal.timeout(30000)]);
    try {
      const latest = await load(signal);
      if (!request.signal.aborted) setSession(latest);
    } catch (cause) {
      if (request.signal.aborted) return;
      if (unauthorized(cause)) expire();
      else setSession({ ...next, error: message });
    } finally {
      if (reads.current === request) reads.current = null;
    }
  }

  function open(task: TaskDto) {
    if (session || disabled || archived || task.parentTaskId !== null || !canWrite()) return;
    const next = { task, view };
    setSession(next);
    void read(
      next,
      async (signal) => ({ ...next, fields: await readProjectFields(task.projectId, signal) }),
      "Couldn’t load fields. Refresh to try again."
    );
  }

  function choose(fieldId: string) {
    if (!session || disabled || error || running.current || !canWrite()) return;
    const next = { ...session, fieldId, draft: undefined, data: undefined, review: false };
    setSession(next);
    const selected = next.fields?.find((item) => item.id === fieldId);
    if (!selected) return reads.current?.abort();
    void read(
      next,
      async (signal) => ({ ...next, data: await readTaskValue(next.task, selected, signal) }),
      "Couldn’t load the value. Refresh to review the latest value."
    );
  }

  async function save(value: FieldValueDto | null) {
    if (!session?.data || !field || error || disabled || running.current || !canWrite()) return;
    running.current = true;
    setOperation("saving");
    try {
      const failed = await changeFieldValue(session.view, session.task, field, value);
      if (!failed) return dismiss(session.task);
      const cause = failed.error;
      setSession({
        ...session,
        revision: failed.revision,
        error:
          cause instanceof ApiError && [404, 409, 412].includes(cause.status) ? stale : unconfirmed,
      });
    } finally {
      running.current = false;
      setOperation(undefined);
    }
  }

  async function recover() {
    if (!session || running.current || availability) return;
    running.current = true;
    setOperation("refreshing");
    reads.current?.abort();
    try {
      const next = await refresh();
      if (!next || next.filterError || next.board === "unsupported") throw new PlanningDataError();
      const task = next.tasks.find((row) => row.id === session.task.id);
      if (!task || !next.view || next.project?.archived) return dismiss(session.task);
      if (BigInt(task.revision) < BigInt(session.revision ?? session.task.revision))
        throw new PlanningDataError();
      const updated = { ...session, task, view: next.view, error: undefined, review: true };
      await read(
        session,
        async (signal) => {
          const fields = await readProjectFields(task.projectId, signal);
          const field = fields.find((item) => item.id === updated.fieldId);
          const data = field && (await readTaskValue(task, field, signal));
          return { ...updated, fields, data };
        },
        "Couldn’t refresh the fields. Try again."
      );
    } catch {
      setSession({ ...session, error: "Couldn’t refresh the fields. Try again." });
    } finally {
      running.current = false;
      setOperation(undefined);
    }
  }

  return {
    session,
    current,
    field,
    draftValue: compatible ? draft.value : undefined,
    gone,
    error,
    operation,
    group,
    id,
    availability,
    disabled,
    choose,
    open,
    save,
    recover,
    cancel: () => {
      if (session && !running.current) dismiss(session.task);
    },
    setDraft: (value: string) => {
      if (session && field)
        setSession({
          ...session,
          draft: { type: field.type, value, label: displayValue(value, session.data) },
        });
    },
  };
}

export type InlineFields = ReturnType<typeof useInlineFields>;

export function InlineFieldButton({
  task,
  editor,
  disabled,
  hidden,
}: {
  task: TaskDto;
  editor: InlineFields;
  disabled: boolean;
  hidden?: boolean;
}) {
  if (hidden) return null;
  const open = editor.session?.task.id === task.id;
  return (
    <button
      type="button"
      className="icon-button inline-field-trigger"
      data-inline-trigger={task.id}
      data-no-card-drag
      aria-expanded={open}
      aria-controls={open ? editor.id : undefined}
      aria-label={`Edit Fields for ${task.title}`}
      title="Edit Custom Fields"
      disabled={Boolean(editor.operation) || (!open && (disabled || Boolean(editor.session)))}
      onClick={() => (open ? editor.cancel() : editor.open(task))}
    >
      <Fields size={16} aria-hidden />
    </button>
  );
}

export function InlineFieldEditor({ editor }: { editor: InlineFields }) {
  const { session, current, group, id, error, operation, gone, availability } = editor;
  const refresh = useRef<HTMLButtonElement>(null);
  useLayoutEffect(() => {
    const focus = document.activeElement;
    if (focus === document.body || focus?.hasAttribute("data-inline-trigger")) {
      group.current?.focus();
    }
    if (error && document.activeElement === group.current && !operation) refresh.current?.focus();
  }, [error, group, operation]);

  if (!session) return null;
  const { draft, task } = session;
  return (
    <fieldset
      className="inline-field-editor"
      data-no-card-drag
      id={id}
      tabIndex={-1}
      aria-label={`Custom Fields for ${current?.title ?? task.title}`}
      ref={group}
      onKeyDown={(event) => {
        if (event.key === "Escape" && !event.defaultPrevented) {
          event.stopPropagation();
          editor.cancel();
        }
      }}
    >
      <ConnectionStatus availability={availability} />
      {gone ? <p role="alert">{unavailable}</p> : <InlineValue editor={editor} session={session} />}
      {gone && draft && <p>Draft Value · {draft.label}</p>}
      {operation && <p role="status">{operation === "saving" ? "Saving…" : "Refreshing…"}</p>}
      <div className="form-actions">
        <button
          type="button"
          className="control"
          disabled={Boolean(operation)}
          onClick={editor.cancel}
        >
          Cancel
        </button>
        {error && !gone && (
          <button
            type="button"
            className="control"
            ref={refresh}
            disabled={Boolean(operation || availability)}
            onClick={editor.recover}
          >
            Refresh
          </button>
        )}
      </div>
    </fieldset>
  );
}

function InlineValue({ editor, session }: { editor: InlineFields; session: Session }) {
  const { field, draftValue, error, operation, availability, disabled } = editor;
  const { fields, data, draft, review, fieldId } = session;
  if (!fields) return error ? <p role="alert">{error}</p> : <p role="status">Loading fields…</p>;
  return (
    <>
      <fieldset disabled={disabled || Boolean(error || operation || availability)}>
        <label>
          Field
          <select
            value={field?.id ?? ""}
            onChange={(event) => editor.choose(event.currentTarget.value)}
          >
            <option value="">{fields.length ? "Choose a Field" : "No Custom Fields"}</option>
            {fields.map((item) => (
              <option key={item.id} value={item.id}>
                {item.title}
              </option>
            ))}
          </select>
        </label>
        {fieldId && !field && <p role="status">This field is no longer available.</p>}
        {field && (data || !error) && (
          <TaskValueForm
            field={field}
            data={data}
            draft={draftValue}
            setDraft={editor.setDraft}
            apply={editor.save}
          />
        )}
      </fieldset>
      {review && data && (
        <p role="status">
          Current Value · {data.current ? displayValue(String(data.current.value), data) : "None"}
        </p>
      )}
      {draft && draftValue === undefined && <p>Draft Value · {draft.label}</p>}
      {error && !operation && <p role="alert">{error}</p>}
    </>
  );
}
