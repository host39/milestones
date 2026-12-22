import {
  formatDate,
  maxTrackedMinutes,
  priorities,
  type Status,
  statuses,
  type Task,
} from "@web/workspace/model";
import { Circle, CircleCheck, CircleDot, X } from "lucide-react";
import { type FormEvent, type ReactNode, useId, useLayoutEffect, useRef } from "react";

export function StatusPill({ status, blocked }: { status: Status | "Icebox"; blocked?: boolean }) {
  const Icon =
    status === "Done" ? CircleCheck : status === "In Progress" || blocked ? CircleDot : Circle;
  return (
    <span className="status" data-state={blocked ? "blocked" : status}>
      <Icon size={11} aria-hidden="true" /> {blocked ? "Blocked" : status}
    </span>
  );
}

export function initials(name: string) {
  return name
    .trim()
    .split(/\s+/)
    .slice(0, 2)
    .map((word) => Array.from(word)[0])
    .join("")
    .toUpperCase();
}

export function Progress({ done, total }: { done: number; total: number }) {
  return (
    <span className="progress">
      <progress
        aria-label={`${done} of ${total} complete`}
        data-complete={total > 0 && done === total}
        max={total || 1}
        value={done}
      />
      <small>
        {done}/{total}
      </small>
    </span>
  );
}

export function Modal({
  title,
  close,
  children,
  variant,
}: {
  title: string;
  close: () => void;
  children: ReactNode;
  variant?: string;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const id = useId();
  useLayoutEffect(() => {
    const element = dialog.current;
    element?.showModal();
    return () => element?.close();
  }, []);
  return (
    <dialog
      ref={dialog}
      className={variant ? `dialog ${variant}` : "dialog"}
      aria-labelledby={id}
      onCancel={(event) => {
        event.preventDefault();
        close();
      }}
    >
      <header className="dialog-title">
        <h2 id={id}>{title}</h2>
        <button type="button" className="icon-button" aria-label={`Close ${title}`} onClick={close}>
          <X size={17} />
        </button>
      </header>
      {children}
    </dialog>
  );
}

export function TaskField({
  field,
  task,
  edit,
}: {
  field: string;
  task: Task;
  edit: (task: Task) => void;
}) {
  const label = `${field} for ${task.title}`;
  switch (field) {
    case "Status":
      return (
        <select
          aria-label={label}
          value={task.status}
          onChange={(event) =>
            edit({ ...task, status: statuses[event.currentTarget.selectedIndex] })
          }
        >
          {statuses.map((status) => (
            <option key={status}>{status}</option>
          ))}
        </select>
      );
    case "Priority":
      return (
        <select
          aria-label={label}
          value={task.priority}
          onChange={(event) =>
            edit({ ...task, priority: priorities[event.currentTarget.selectedIndex] })
          }
        >
          {priorities.map((priority) => (
            <option key={priority}>{priority}</option>
          ))}
        </select>
      );
    case "Due":
    case "Start": {
      const key = field === "Due" ? "due" : "start";
      return (
        <input
          key={task[key]}
          type="date"
          aria-label={label}
          title={formatDate(task[key])}
          value={task[key]}
          onChange={(event) => edit({ ...task, [key]: event.currentTarget.value })}
        />
      );
    }
    case "Estimate":
      return (
        <input
          aria-label={label}
          type="number"
          min="0"
          max="100000"
          value={task.estimate || ""}
          onChange={(event) => {
            const value = event.currentTarget.valueAsNumber || 0;
            if (value >= 0 && value <= 100000) edit({ ...task, estimate: value });
          }}
        />
      );
    case "Time Tracked (Minutes)":
      return (
        <input
          key={task.trackedMinutes}
          aria-label={label}
          type="number"
          min="0"
          max={maxTrackedMinutes}
          step="1"
          defaultValue={task.trackedMinutes}
          onBlur={(event) => {
            const input = event.currentTarget;
            if (!input.validity.valid) {
              input.value = task.trackedMinutes?.toString() ?? "";
              return;
            }
            edit({ ...task, trackedMinutes: input.value ? input.valueAsNumber : undefined });
          }}
          onKeyDown={(event) => {
            if (event.key === "Enter") event.currentTarget.blur();
          }}
        />
      );
    case "Iteration":
      return (
        <input
          key={task.iteration}
          aria-label={label}
          defaultValue={task.iteration}
          maxLength={60}
          onBlur={(event) => edit({ ...task, iteration: event.currentTarget.value.trim() })}
        />
      );
    case "Labels":
      return (
        <input
          key={task.labels.join(", ")}
          aria-label={label}
          defaultValue={task.labels.join(", ")}
          maxLength={160}
          onBlur={(event) =>
            edit({
              ...task,
              labels: event.currentTarget.value
                .split(",")
                .map((value) => value.trim())
                .filter(Boolean),
            })
          }
        />
      );
    default:
      return null;
  }
}

export function submitTitle(event: FormEvent<HTMLFormElement>, submit: (title: string) => void) {
  event.preventDefault();
  const title = String(new FormData(event.currentTarget).get("title") ?? "").trim();
  if (title) submit(title);
}
