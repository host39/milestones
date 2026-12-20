import type { SharedProjectDto, SharedTaskDto } from "@milestones/contracts";
import { ApiError } from "@web/api/errors";
import {
  listSharedTasks,
  needsShareSession,
  readSharedProject,
  shareAccountId,
} from "@web/api/sharing";
import { messages } from "@web/auth/messages";
import { PageTitle } from "@web/components/Layout/PageTitle";
import type { PlanningConnection } from "@web/planning/data";
import { taskPriority, taskStatus } from "@web/planning/lists";
import { SharedTaskEditor } from "@web/planning/shared-task-editor";
import { SharingPagination, sharingPageSize } from "@web/planning/sharing-pagination";
import { TaskComments } from "@web/planning/task-comments";
import { Modal } from "@web/workspace/controls";
import { useCallback, useEffect, useRef, useState } from "react";
import { Link } from "react-router-dom";

type Tasks = Awaited<ReturnType<typeof listSharedTasks>> | "failed" | undefined;
type Result =
  | { kind: "loading" | "unavailable" | "error" }
  | { kind: "ready"; summary: SharedProjectDto; tasks: Tasks };

const statuses = { open: "Open", inProgress: "In Progress", completed: "Completed" };

export default function SharedProject({
  id,
  owner,
  connection,
  recheck,
  signOut,
  logoutFailed,
}: {
  id: string;
  owner: string;
  connection: PlanningConnection;
  recheck: () => void;
  signOut: () => void;
  logoutFailed: boolean;
}) {
  const project = shareAccountId.safeParse(id);
  return (
    <main className="auth">
      <div className="auth-panel">
        <Link to="/" className="wordmark">
          Milestones
        </Link>
        <PageTitle page="Shared Project Summary" />
        {project.success && connection.phase === "verified" ? (
          <Summary id={project.data} owner={owner} recheck={recheck} />
        ) : (
          <>
            <h1>Shared Project Summary</h1>
            <p role="status">
              {!project.success
                ? "This shared project is unavailable."
                : connection.phase === "offline"
                  ? "Reconnect to view this project."
                  : "Checking your account…"}
            </p>
          </>
        )}
        {logoutFailed && <p role="alert">{messages.logoutFailed}</p>}
        <button type="button" className="control" onClick={signOut}>
          {messages.signOut}
        </button>
      </div>
    </main>
  );
}

function Summary({ id, owner, recheck }: { id: string; owner: string; recheck: () => void }) {
  const [offset, setOffset] = useState(0);
  const [editing, setEditing] = useState<string>();
  const [commenting, setCommenting] = useState<Pick<SharedTaskDto, "id" | "title">>();
  const [result, setResult] = useState<Result>({ kind: "loading" });
  const active = useRef<AbortController | null>(null);
  const refresh = useCallback(() => {
    active.current?.abort();
    const request = new AbortController();
    active.current = request;
    setResult({ kind: "loading" });
    const tasks = listSharedTasks(id, owner, sharingPageSize, offset, request.signal).catch(
      (error: unknown) => {
        if (error instanceof ApiError && error.status === 404) return undefined;
        if (request.signal.aborted || needsShareSession(error)) throw error;
        return "failed" as const;
      }
    );
    void Promise.all([readSharedProject(id, owner, request.signal), tasks]).then(
      ([summary, tasks]) => {
        if (!request.signal.aborted) setResult({ kind: "ready", summary, tasks });
      },
      (error: unknown) => {
        if (request.signal.aborted) return;
        if (needsShareSession(error)) {
          setResult({ kind: "unavailable" });
          recheck();
          return;
        }
        setResult({
          kind: error instanceof ApiError && error.status === 404 ? "unavailable" : "error",
        });
      }
    );
  }, [id, offset, owner, recheck]);

  useEffect(() => {
    refresh();
    return () => active.current?.abort();
  }, [refresh]);
  useEffect(() => {
    if (editing || commenting) return;
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  }, [commenting, editing, refresh]);

  if (result.kind === "ready") {
    const { title, description, status, start, end } = result.summary;
    return (
      <>
        <h1>{title}</h1>
        {description && <p>{description}</p>}
        <dl className="detail-fields">
          <div>
            <dt>Status</dt>
            <dd>{statuses[status]}</dd>
          </div>
          {start && (
            <div>
              <dt>Start Date</dt>
              <dd>
                <time dateTime={start}>{start}</time>
              </dd>
            </div>
          )}
          {end && (
            <div>
              <dt>End Date</dt>
              <dd>
                <time dateTime={end}>{end}</time>
              </dd>
            </div>
          )}
        </dl>
        <SharedTasks
          tasks={result.tasks}
          offset={offset}
          select={setOffset}
          edit={setEditing}
          comment={setCommenting}
        />
        {editing && (
          <SharedTaskEditor
            key={editing}
            owner={owner}
            project={id}
            task={editing}
            close={() => setEditing(undefined)}
            refresh={refresh}
            recheck={recheck}
          />
        )}
        {commenting && (
          <Modal
            title={`Comments for ${commenting.title}`}
            variant="small-dialog"
            close={() => {
              setCommenting(undefined);
              refresh();
            }}
          >
            <TaskComments
              key={commenting.id}
              owner={owner}
              project={id}
              task={commenting.id}
              shared
              canPost={Boolean(result.tasks && result.tasks !== "failed" && result.tasks.canEdit)}
              expire={recheck}
            />
          </Modal>
        )}
        <button type="button" className="control" onClick={refresh}>
          Refresh Project
        </button>
      </>
    );
  }

  return (
    <>
      <h1>Shared Project Summary</h1>
      {result.kind === "loading" && <p role="status">Loading summary…</p>}
      {result.kind === "unavailable" && <p role="alert">This shared project is unavailable.</p>}
      {result.kind === "error" && (
        <>
          <p role="alert">Couldn’t load the project summary.</p>
          <button type="button" className="control" onClick={refresh}>
            Retry
          </button>
        </>
      )}
    </>
  );
}

function SharedTasks({
  tasks,
  offset,
  select,
  edit,
  comment,
}: {
  tasks: Tasks;
  offset: number;
  select: (offset: number) => void;
  edit: (id: string) => void;
  comment: (task: Pick<SharedTaskDto, "id" | "title">) => void;
}) {
  if (!tasks) return null;
  if (tasks === "failed") return <p role="alert">Couldn’t load shared tasks.</p>;
  return (
    <section className="shared-tasks" aria-label="Shared tasks">
      <h2>Tasks</h2>
      {tasks.items.length ? (
        <ul className="project-list">
          {tasks.items.map((item) => (
            <li className="project-card" key={item.id}>
              <strong>{item.title}</strong>
              {item.assigneeName && <span>Assigned to {item.assigneeName}</span>}
              <span>
                {taskStatus[item.status]} · {taskPriority[item.priority]}
              </span>
              {item.start && (
                <span>
                  Starts <time dateTime={item.start}>{item.start}</time>
                </span>
              )}
              {item.end && (
                <span>
                  Due <time dateTime={item.end}>{item.end}</time>
                </span>
              )}
              <div className="form-actions">
                {tasks.canEdit && (
                  <button
                    type="button"
                    className="control"
                    aria-label={`Edit ${item.title}`}
                    onClick={() => edit(item.id)}
                  >
                    Edit Task
                  </button>
                )}
                <button
                  type="button"
                  className="control"
                  aria-label={`Comments for ${item.title}`}
                  onClick={() => comment(item)}
                >
                  Comments
                </button>
              </div>
            </li>
          ))}
        </ul>
      ) : (
        <p>No tasks on this page.</p>
      )}
      <SharingPagination offset={offset} total={tasks.total} select={select} />
    </section>
  );
}
