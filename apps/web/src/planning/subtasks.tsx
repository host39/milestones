import { createTaskRequestSchema, type TaskDto } from "@milestones/contracts";
import { readSubtasks, unauthorized } from "@web/planning/data";
import { taskStatus } from "@web/planning/lists";
import { StatusPill } from "@web/workspace/controls";
import { type FormEvent, useEffect, useState } from "react";

type Props = {
  parent: TaskDto;
  online: boolean;
  open: boolean;
  locked: boolean;
  expire: () => void;
  edit: (task: TaskDto) => void;
  create: (title: string) => Promise<boolean>;
};

export function Subtasks({ parent, online, open, locked, expire, edit, create }: Props) {
  const [snapshot, setSnapshot] = useState<{
    parent: TaskDto;
    attempt: number;
    rows: TaskDto[] | "failed";
  }>();
  const [attempt, setAttempt] = useState(0);
  const [title, setTitle] = useState("");
  const [invalid, setInvalid] = useState(false);
  const rows =
    snapshot?.parent === parent && snapshot.attempt === attempt ? snapshot.rows : undefined;
  const disabled = locked || !rows || rows === "failed";

  useEffect(() => {
    if (!online || !open) return;
    const request = new AbortController();
    void readSubtasks(parent, request.signal).then(
      (rows) => {
        if (!request.signal.aborted) setSnapshot({ parent, attempt, rows });
      },
      (error: unknown) => {
        if (request.signal.aborted) return;
        if (unauthorized(error)) expire();
        else setSnapshot({ parent, attempt, rows: "failed" });
      }
    );
    return () => request.abort();
  }, [attempt, expire, online, open, parent]);

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (disabled) return;
    const name = title.trim();
    if (!createTaskRequestSchema.shape.title.safeParse(name).success) return setInvalid(true);
    if (await create(name)) setTitle("");
  }

  if (!open) return null;

  return (
    <>
      <SubtaskRows
        rows={rows}
        online={online}
        disabled={disabled || Boolean(title)}
        edit={edit}
        retry={() => setAttempt((attempt) => attempt + 1)}
      />
      <form onSubmit={submit}>
        <label>
          Subtask Title
          <input
            required
            value={title}
            disabled={disabled}
            onChange={(event) => {
              setTitle(event.currentTarget.value);
              setInvalid(false);
            }}
          />
        </label>
        {invalid && <p role="alert">Enter a title between 1 and 160 characters.</p>}
        <button type="submit" className="control" disabled={disabled || !title.trim()}>
          Add Subtask
        </button>
      </form>
    </>
  );
}

function SubtaskRows({
  rows,
  online,
  disabled,
  edit,
  retry,
}: {
  rows?: TaskDto[] | "failed";
  online: boolean;
  disabled: boolean;
  edit: Props["edit"];
  retry: () => void;
}) {
  if (rows === "failed") {
    return (
      <p role="status">
        Couldn’t load subtasks.{" "}
        {online && (
          <button type="button" className="control" onClick={retry}>
            Retry Subtasks
          </button>
        )}
      </p>
    );
  }
  if (!rows?.length) {
    return (
      <p>
        {rows ? "No subtasks." : online ? "Loading subtasks…" : "Subtasks are unavailable offline."}
      </p>
    );
  }
  return (
    <ul aria-label="Subtask List">
      {rows.map((task) => (
        <li className="task-cell" key={task.id}>
          <button type="button" className="control" disabled={disabled} onClick={() => edit(task)}>
            {task.title}
          </button>
          <StatusPill status={taskStatus[task.status]} />
        </li>
      ))}
    </ul>
  );
}
