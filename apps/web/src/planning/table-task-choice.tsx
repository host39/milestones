import { patchTaskRequestSchema, type TaskDto } from "@milestones/contracts";
import type { usePlanning } from "@web/planning/data";
import { taskPriority, taskStatus } from "@web/planning/lists";
import { StatusPill } from "@web/workspace/controls";
import { type ClipboardEvent, useLayoutEffect, useRef, useState } from "react";

type PlanningField = "status" | "priority";
const labels = { status: "Status", priority: "Priority" };
const choices = { status: Object.entries(taskStatus), priority: Object.entries(taskPriority) };

type Props = {
  task: TaskDto;
  field: PlanningField;
  disabled: boolean;
  editable: boolean;
  canWrite: () => boolean;
  change: ReturnType<typeof usePlanning>["changeTask"];
};

function choiceLabel(task: TaskDto, field: PlanningField) {
  return field === "status" ? (
    <StatusPill status={taskStatus[task.status]} />
  ) : (
    <small className="capitalize table-priority">{task.priority}</small>
  );
}

export function TableTaskChoice({ editable, ...props }: Props) {
  return editable ? <EditableChoice {...props} /> : choiceLabel(props.task, props.field);
}

function EditableChoice({ task, field, disabled, canWrite, change }: Omit<Props, "editable">) {
  const [notice, setNotice] = useState("");
  const [editing, setEditing] = useState(false);
  const select = useRef<HTMLSelectElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const restoreFocus = useRef(false);
  useLayoutEffect(() => {
    if (editing) select.current?.focus();
    else if (restoreFocus.current && !disabled) {
      if (document.activeElement === document.body) button.current?.focus();
      restoreFocus.current = false;
    }
  }, [disabled, editing]);
  const pending = useRef(false);
  const title = labels[field];
  const options = choices[field];
  const current = task[field];

  async function apply(input: string) {
    if (disabled || pending.current || !canWrite()) return;
    const value = input.trim().toLowerCase();
    const option = options.find(
      ([key, label]) => key.toLowerCase() === value || label.toLowerCase() === value
    );
    if (!option) {
      setNotice(`Paste one valid ${title.toLowerCase()} value.`);
      return;
    }
    setNotice("");
    if (option[0] === current) return;
    pending.current = true;
    try {
      const failure = await change(task, patchTaskRequestSchema.parse({ [field]: option[0] }));
      if (failure)
        setNotice(`Couldn’t save ${title.toLowerCase()}. Refresh the table to review it.`);
    } finally {
      pending.current = false;
    }
  }

  function copy(event: ClipboardEvent<HTMLElement>) {
    const label = options.find(([key]) => key === current)?.[1];
    if (!label) return;
    event.preventDefault();
    event.clipboardData.setData("text/plain", label);
  }

  function paste(event: ClipboardEvent<HTMLElement>) {
    event.preventDefault();
    void apply(event.clipboardData.getData("text/plain"));
  }

  const name = `Edit ${title} for ${task.title}`;
  const valueLabel = field === "status" ? taskStatus[task.status] : taskPriority[task.priority];
  return (
    <div className="table-task-choice">
      {editing ? (
        <select
          ref={select}
          className="control"
          aria-label={name}
          aria-disabled={disabled}
          value={current}
          onBlur={() => setEditing(false)}
          onChange={(event) => {
            restoreFocus.current = true;
            setEditing(false);
            void apply(event.currentTarget.value);
          }}
          onKeyDown={(event) => {
            if (event.key === "Escape") {
              restoreFocus.current = true;
              setEditing(false);
            }
          }}
          onCopy={copy}
          onPaste={paste}
        >
          {options.map(([value, label]) => (
            <option value={value} key={value}>
              {label}
            </option>
          ))}
        </select>
      ) : (
        <button
          ref={button}
          type="button"
          className="table-task-choice-trigger"
          aria-label={`${valueLabel}, ${name}`}
          disabled={disabled}
          onClick={() => setEditing(true)}
          onCopy={copy}
          onPaste={paste}
        >
          {choiceLabel(task, field)}
        </button>
      )}
      {notice && <small role="alert">{notice}</small>}
    </div>
  );
}
