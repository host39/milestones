import { type AppLinkDto, appLinkSchema, type TaskDto } from "@milestones/contracts";
import { getTask, taskETag } from "@web/api/planning";
import { changeTaskLink, getTaskLinks } from "@web/api/task-links";
import { unauthorized } from "@web/planning/data";
import { TaskHabits } from "@web/planning/task-habits";
import { ImportedTaskiesTime } from "@web/planning/taskies-time";
import { useCallback, useEffect, useRef, useState } from "react";

type Snapshot = Awaited<ReturnType<typeof getTaskLinks>>;

type Props = {
  task: TaskDto;
  owner: string;
  online: boolean;
  locked: boolean;
  expire: () => void;
  reloadTask: () => void;
  begin: (request: AbortController) => boolean;
  finish: (request: AbortController, result: { task: TaskDto } | { error: unknown }) => void;
};

export type TaskLinkControls = {
  snapshot?: Snapshot;
  error: string;
  reload: () => void;
  save: (link: AppLinkDto, action: "link" | "unlink") => Promise<void>;
};

export function TaskAppLinks(props: Props) {
  const { task, owner, online, locked, expire, reloadTask, begin, finish } = props;
  const [snapshot, setSnapshot] = useState<Snapshot>();
  const [error, setError] = useState("");
  const reading = useRef<AbortController | null>(null);

  const reload = useCallback(() => {
    if (!online) return;
    reading.current?.abort();
    const request = new AbortController();
    reading.current = request;
    setSnapshot(undefined);
    setError("");
    void getTaskLinks(task, request.signal, owner).then(
      (value) => {
        if (!request.signal.aborted) setSnapshot(value);
      },
      (failure: unknown) => {
        if (request.signal.aborted) return;
        if (unauthorized(failure)) expire();
        else setError("Couldn’t load app links.");
      }
    );
  }, [expire, online, owner, task]);

  useEffect(() => {
    reload();
    return () => reading.current?.abort();
  }, [reload]);

  const stale = snapshot?.etag !== taskETag(task);
  async function save(link: AppLinkDto, action: "link" | "unlink") {
    if (locked || !online || !snapshot || stale) return;
    const request = new AbortController();
    if (!begin(request)) return;
    try {
      await changeTaskLink(task, link, snapshot.etag, action, request.signal, owner);
      const latest = await getTask(task, request.signal, owner);
      finish(request, { task: latest });
    } catch (error) {
      finish(request, { error });
    }
  }

  const taskies = snapshot?.items.filter((link) => link.app === "taskies");
  return (
    <>
      {taskies && taskies.length > 0 && (
        <section className="dialog-form" aria-label="Taskies Links">
          <h3>Taskies</h3>
          {stale && online && (
            <div role="status">
              <p>Task details changed. Refresh before editing links.</p>
              <button type="button" className="control" disabled={locked} onClick={reloadTask}>
                Refresh Task Details
              </button>
            </div>
          )}
          <ul aria-label="Linked Taskies Tasks">
            {taskies.map((link) => {
              const change = snapshot?.taskiesLastChanges?.find(
                ({ server, id }) => server === link.server && id === link.id
              );
              return (
                <li key={JSON.stringify([link.server, link.id])} className="form-actions">
                  {!stale && change && (
                    <span>
                      Last accepted Taskies change{" "}
                      <time dateTime={change.acceptedAt}>
                        {new Date(change.acceptedAt).toLocaleString()}
                      </time>
                    </span>
                  )}
                  {online && (
                    <a
                      className="control"
                      href={taskiesPage(link)}
                      target="_blank"
                      rel="noopener noreferrer"
                    >
                      Open in Taskies
                    </a>
                  )}
                  <button
                    type="button"
                    className="control"
                    disabled={locked || stale || !online}
                    onClick={() => void save(link, "unlink")}
                  >
                    Unlink Taskies
                  </button>
                </li>
              );
            })}
          </ul>
          {!stale &&
            online &&
            taskies.map((link) => {
              const time = snapshot?.taskiesTime?.find(
                ({ server, id }) => server === link.server && id === link.id
              );
              return (
                time && (
                  <ImportedTaskiesTime
                    key={JSON.stringify([link.server, link.id, task.revision])}
                    link={link}
                    entryCount={time.entryCount}
                    task={task}
                    owner={owner}
                    expire={expire}
                  />
                )
              );
            })}
          {!stale &&
            snapshot?.taskiesRecurrence?.map((summary) => (
              <dl className="detail-fields" key={JSON.stringify([summary.server, summary.id])}>
                <div>
                  <dt>Next Occurrence</dt>
                  <dd>{summary.nextOccurrence ?? "None Scheduled"}</dd>
                </div>
                <div>
                  <dt>Total Completions</dt>
                  <dd>{summary.total}</dd>
                </div>
                <div>
                  <dt>Last Completion</dt>
                  <dd>
                    {summary.lastCompletedAt === null
                      ? "None Yet"
                      : new Date(summary.lastCompletedAt).toLocaleDateString()}
                  </dd>
                </div>
              </dl>
            ))}
        </section>
      )}
      <TaskHabits {...props} snapshot={snapshot} error={error} reload={reload} save={save} />
    </>
  );
}

function taskiesPage(link: AppLinkDto): string {
  const { server, id } = appLinkSchema.parse(link);
  const url = new URL(`${server}/`);
  url.searchParams.set("task", id);
  return url.href;
}
