import { Progress, submitTitle, TaskField } from "@web/workspace/controls";
import type { Task, Workspace } from "@web/workspace/model";
import { taskUrl } from "@web/workspace/navigation";
import { ArrowUpRight, CheckSquare, Link2, Plus, Trash2, X } from "lucide-react";
import { useState } from "react";
import Markdown from "react-markdown";
import { Link } from "react-router-dom";

const imageTypes = new Set(["image/png", "image/jpeg", "image/webp", "image/gif"]);

function readImage(file: File) {
  return new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () =>
      typeof reader.result === "string"
        ? resolve(reader.result)
        : reject(new Error("Image could not be read."));
    reader.onerror = () => reject(new Error("Image could not be read."));
    reader.readAsDataURL(file);
  });
}

type Props = {
  task: Task;
  data: Workspace;
  close?: () => void;
  edit: (task: Task) => void;
  remove: () => void;
};

export function TaskPanel({ task, data, close, edit, remove }: Props) {
  const [editing, setEditing] = useState(false);
  const [error, setError] = useState("");
  const [draft, setDraft] = useState(task.description);
  const [confirming, setConfirming] = useState(false);
  const project = data.projects.find((item) => item.id === task.project);

  async function attach(file: File) {
    if (!imageTypes.has(file.type) || file.size > 512_000 || task.attachments.length >= 4) {
      setError("Choose a PNG, JPEG, WebP or GIF up to 500 KB. Each task can hold four images.");
      return;
    }
    try {
      const content = await readImage(file);
      edit({
        ...task,
        attachments: [
          ...task.attachments,
          { id: crypto.randomUUID(), name: file.name, data: content },
        ],
      });
      setError("");
    } catch {
      setError("The image could not be read.");
    }
  }

  return (
    <aside
      className={close ? "detail-panel detail-sheet" : "detail-panel full-detail"}
      aria-label="Task details"
    >
      <header className="detail-tools">
        <small>{project?.title} / Task</small>
        {close && (
          <>
            <Link className="text-button" to={taskUrl(task.id)} aria-label="Open task full page">
              <ArrowUpRight size={15} /> Open Full Page
            </Link>
            <button
              type="button"
              className="icon-button"
              aria-label="Close task details"
              onClick={close}
            >
              <X size={16} />
            </button>
          </>
        )}
      </header>
      <form onSubmit={(event) => submitTitle(event, (title) => edit({ ...task, title }))}>
        <h1 className="task-heading">
          <input
            name="title"
            aria-label="Task title"
            key={task.title}
            defaultValue={task.title}
            maxLength={160}
            required
            onBlur={(event) => event.currentTarget.form?.requestSubmit()}
          />
        </h1>
      </form>
      <dl className="detail-fields">
        {[
          "Status",
          "Priority",
          "Start",
          "Due",
          "Estimate",
          "Time Tracked (Minutes)",
          "Iteration",
          "Labels",
        ].map((field) => (
          <div key={field}>
            <dt>{field}</dt>
            <dd>
              <TaskField task={task} field={field} edit={edit} />
            </dd>
          </div>
        ))}
      </dl>
      <section className="detail-section">
        <header>
          <h2>Description</h2>
          <button
            type="button"
            className="text-button"
            onClick={() => {
              setDraft(task.description);
              setEditing(!editing);
            }}
          >
            {editing ? "Cancel" : "Edit"}
          </button>
        </header>
        {editing ? (
          <div className="description-edit">
            <textarea
              aria-label="Markdown description"
              maxLength={10000}
              value={draft}
              onChange={(event) => setDraft(event.currentTarget.value)}
              onPaste={(event) => {
                const file = event.clipboardData.files[0];
                if (file) {
                  event.preventDefault();
                  void attach(file);
                }
              }}
              onDragOver={(event) => event.preventDefault()}
              onDrop={(event) => {
                event.preventDefault();
                const file = event.dataTransfer.files[0];
                if (file) void attach(file);
              }}
            />
            <button
              type="button"
              className="control"
              onClick={() => {
                edit({ ...task, description: draft });
                setEditing(false);
              }}
            >
              Save Description
            </button>
          </div>
        ) : (
          <Markdown skipHtml disallowedElements={["img", "a"]} unwrapDisallowed>
            {task.description || "No description"}
          </Markdown>
        )}
      </section>
      <section className="detail-section">
        <header>
          <h2>Subtasks</h2>
          {task.subtasks.length > 0 && (
            <Progress
              done={task.subtasks.filter((item) => item.done).length}
              total={task.subtasks.length}
            />
          )}
        </header>
        {task.subtasks.map((subtask) => (
          <label className="subtask" key={subtask.id}>
            <input
              type="checkbox"
              checked={subtask.done}
              onChange={() =>
                edit({
                  ...task,
                  subtasks: task.subtasks.map((item) =>
                    item.id === subtask.id ? { ...item, done: !item.done } : item
                  ),
                })
              }
            />{" "}
            {subtask.title}
          </label>
        ))}
        <form
          className="inline-form"
          onSubmit={(event) => {
            const form = event.currentTarget;
            submitTitle(event, (title) => {
              edit({
                ...task,
                subtasks: [...task.subtasks, { id: crypto.randomUUID(), title, done: false }],
              });
              form.reset();
            });
          }}
        >
          <input
            name="title"
            aria-label="New subtask"
            placeholder="Add Subtask"
            maxLength={160}
            required
          />
          <button type="submit" className="icon-button" aria-label="Add subtask">
            <Plus size={16} />
          </button>
        </form>
      </section>
      <section className="detail-section">
        <header>
          <h2>Dependencies</h2>
        </header>
        {task.dependencies.map((id) => (
          <div className="dependency" key={id}>
            <Link2 size={14} />
            <Link to={taskUrl(id)}>
              {data.tasks.find((item) => item.id === id)?.title ?? "Removed task"}
            </Link>
            <button
              className="icon-button"
              aria-label="Remove dependency"
              type="button"
              onClick={() =>
                edit({ ...task, dependencies: task.dependencies.filter((entry) => entry !== id) })
              }
            >
              <X size={13} />
            </button>
          </div>
        ))}
        <select
          aria-label="Add dependency"
          value=""
          onChange={(event) => {
            const id = event.currentTarget.value;
            if (id) edit({ ...task, dependencies: [...task.dependencies, id] });
          }}
        >
          <option value="">Add Dependency</option>
          {data.tasks
            .filter(
              (item) =>
                item.id !== task.id &&
                !task.dependencies.includes(item.id) &&
                !item.dependencies.includes(task.id)
            )
            .map((item) => (
              <option key={item.id} value={item.id}>
                {item.title}
              </option>
            ))}
        </select>
      </section>
      <section className="detail-section">
        <header>
          <h2>Attachments</h2>
        </header>
        <input
          type="file"
          aria-label="Attach image"
          accept="image/png,image/jpeg,image/webp,image/gif"
          onChange={(event) => {
            const file = event.currentTarget.files?.[0];
            event.currentTarget.value = "";
            if (file) void attach(file);
          }}
        />
        {error && (
          <p role="alert" className="risk">
            {error}
          </p>
        )}
        {task.attachments.map((attachment) => (
          <div key={attachment.id} className="attachment">
            <img src={attachment.data} alt={attachment.name} />
            <button
              type="button"
              className="text-button"
              onClick={() =>
                edit({
                  ...task,
                  attachments: task.attachments.filter((item) => item.id !== attachment.id),
                })
              }
            >
              Remove Image
            </button>
          </div>
        ))}
      </section>
      {task.activity.length > 0 && (
        <section className="detail-section">
          <header>
            <h2>Activity</h2>
          </header>
          <ul>
            {task.activity.map((item) => (
              <li key={item.id}>{item.text}</li>
            ))}
          </ul>
        </section>
      )}
      <footer className="detail-actions">
        <button
          type="button"
          className="primary"
          onClick={() => edit({ ...task, status: task.status === "Done" ? "Todo" : "Done" })}
        >
          <CheckSquare size={16} /> {task.status === "Done" ? "Reopen Task" : "Mark Done"}
        </button>
        <button
          type="button"
          className="icon-button risk"
          aria-label={confirming ? "Confirm task deletion" : "Delete task"}
          onClick={() => (confirming ? remove() : setConfirming(true))}
        >
          <Trash2 size={15} />
          {confirming && "Delete"}
        </button>
        {confirming && (
          <button type="button" className="control" onClick={() => setConfirming(false)}>
            Cancel
          </button>
        )}
      </footer>
    </aside>
  );
}
