import type { ProjectDto } from "@milestones/contracts";
import { ApiError } from "@web/api/errors";
import {
  changeProjectReader,
  listProjectReaders,
  needsShareSession,
  type ReaderChange,
  shareAccountId,
  sharedProjectPath,
} from "@web/api/sharing";
import { ConnectionStatus, type PlanningWriteAccess } from "@web/planning/connection";
import { SharingPagination, sharingPageSize } from "@web/planning/sharing-pagination";
import { Modal } from "@web/workspace/controls";
import { type FormEvent, useCallback, useEffect, useRef, useState } from "react";
import { useHref } from "react-router-dom";

type ShareAccess = {
  owner: string;
  access: PlanningWriteAccess;
  expire: () => void;
};

export function ProjectShareAction({
  project,
  disabled,
  expire,
  ...access
}: ShareAccess & { project?: ProjectDto; disabled: boolean }) {
  const [open, setOpen] = useState(false);
  const close = useCallback(() => setOpen(false), []);
  const lost = useCallback(() => {
    close();
    expire();
  }, [close, expire]);
  if (!project) return null;
  return (
    <>
      <button type="button" className="control" disabled={disabled} onClick={() => setOpen(true)}>
        Share
      </button>
      {open && <ShareProject {...access} project={project} close={close} expire={lost} />}
    </>
  );
}

function shareError(error: unknown) {
  return error instanceof ApiError && error.status === 404
    ? "That project or account is unavailable."
    : "Couldn’t update access. Try again.";
}

function ShareProject({
  project,
  owner,
  access,
  expire,
  close,
}: ShareAccess & {
  project: ProjectDto;
  close: () => void;
}) {
  const href = useHref(sharedProjectPath(project.id));
  const link = new URL(href, window.location.href).href;
  const [reader, setReader] = useState("");
  const [busy, setBusy] = useState(false);
  const [query, setQuery] = useState({ offset: 0 });
  const [notice, setNotice] = useState<{ message: string; error?: boolean }>();
  const [readers, setReaders] = useState<
    Awaited<ReturnType<typeof listProjectReaders>> | "failed"
  >();
  const active = useRef<AbortController | null>(null);
  const ready = !access.availability;
  const projectId = project.id;

  useEffect(() => () => active.current?.abort(), []);

  useEffect(() => {
    setReaders(undefined);
    if (!ready) return;
    const request = new AbortController();
    void listProjectReaders(projectId, owner, sharingPageSize, query.offset, request.signal).then(
      (page) => {
        if (!request.signal.aborted) setReaders(page);
      },
      (error: unknown) => {
        if (request.signal.aborted) return;
        if (needsShareSession(error)) expire();
        else setReaders("failed");
      }
    );
    return () => request.abort();
  }, [expire, owner, projectId, query, ready]);

  async function saveReader(change: ReaderChange, readerId: string) {
    if (active.current || !access.canWrite() || (change !== "revoke" && project.archived)) return;
    const request = new AbortController();
    active.current = request;
    setBusy(true);
    setNotice(undefined);
    try {
      await changeProjectReader(projectId, readerId, owner, change, request.signal);
      request.signal.throwIfAborted();
      setQuery({ offset: 0 });
      setNotice({ message: change === "revoke" ? "Access revoked." : "Access granted." });
    } catch (error) {
      if (request.signal.aborted) return;
      if (needsShareSession(error)) {
        expire();
        return;
      }
      setNotice({ message: shareError(error), error: true });
    } finally {
      active.current = null;
      setBusy(false);
    }
  }

  function grant(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const account = shareAccountId.safeParse(reader.trim().toLowerCase());
    if (!account.success || account.data === owner) {
      setNotice({ message: "Enter another account’s ID from Settings.", error: true });
      return;
    }
    const scope = new FormData(event.currentTarget).get("scope");
    if (scope === "summary" || scope === "tasks" || scope === "write")
      void saveReader(scope, account.data);
  }

  async function copy() {
    try {
      await navigator.clipboard.writeText(link);
      setNotice({ message: "Link copied." });
    } catch {
      setNotice({ message: "Select the link and copy it manually.", error: true });
    }
  }

  return (
    <Modal title="Share Project" variant="small-dialog" close={close}>
      <form className="dialog-form" onSubmit={grant}>
        <ConnectionStatus availability={access.availability} />
        <label>
          Project Link
          <input value={link} readOnly onFocus={(event) => event.currentTarget.select()} />
        </label>
        <p>Readers must sign in with an account you grant access to.</p>
        <button type="button" className="control" onClick={() => void copy()}>
          Copy Link
        </button>
        <label>
          Reader Account ID
          <input
            autoCapitalize="none"
            autoComplete="off"
            spellCheck={false}
            required
            value={reader}
            disabled={busy}
            onChange={(event) => {
              setReader(event.currentTarget.value);
              setNotice(undefined);
            }}
          />
        </label>
        <label>
          Access
          <select name="scope" defaultValue="summary" disabled={busy || project.archived}>
            <option value="summary">View Summary</option>
            <option value="tasks">View Summary and Tasks</option>
            <option value="write">Edit Task Status and Priority</option>
          </select>
        </label>
        <button
          type="submit"
          className="primary"
          disabled={busy || project.archived || !access.canWrite()}
        >
          Grant Access
        </button>
        {notice && <p role={notice.error ? "alert" : "status"}>{notice.message}</p>}
      </form>
      {ready && (
        <section className="sharing-readers" aria-label="Readers">
          <h3>Readers</h3>
          {readers === "failed" ? (
            <>
              <p role="alert">Couldn’t load readers.</p>
              <button
                type="button"
                className="control"
                onClick={() => setQuery({ offset: query.offset })}
              >
                Retry
              </button>
            </>
          ) : readers ? (
            <>
              {readers.items.length ? (
                <ul>
                  {readers.items.map((item) => (
                    <li key={item.id}>
                      <span>
                        <code>{item.id}</code>
                        <small>
                          {item.writeTasks
                            ? "Task status and priority editor"
                            : item.readTasks
                              ? "Summary and tasks"
                              : "Summary"}
                        </small>
                      </span>
                      <button
                        type="button"
                        className="control"
                        aria-label={`Revoke access for ${item.id}`}
                        disabled={busy || !access.canWrite()}
                        onClick={() => void saveReader("revoke", item.id)}
                      >
                        Revoke
                      </button>
                    </li>
                  ))}
                </ul>
              ) : (
                <p>No readers on this page.</p>
              )}
              <SharingPagination
                offset={query.offset}
                total={readers.total}
                select={(offset) => setQuery({ offset })}
                disabled={busy}
              />
            </>
          ) : (
            <p role="status">Loading readers…</p>
          )}
        </section>
      )}
    </Modal>
  );
}
