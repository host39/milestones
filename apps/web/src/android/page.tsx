import {
  type Account,
  type Connection,
  code,
  connect,
  logout,
  message,
  read,
  restore,
  signIn,
} from "@web/android/api";
import { messages } from "@web/auth/messages";
import { PageTitle } from "@web/components/Layout/PageTitle";
import { projectStatus, taskStatus } from "@web/planning/lists";
import { StatusPill } from "@web/workspace/controls";
import { formatDate } from "@web/workspace/model";
import { type SubmitEvent, useCallback, useEffect, useRef, useState } from "react";

const logo = new URL("../../../../docs/brand/logo/svg/milestones-icon.svg", import.meta.url).href;

export default function Android() {
  const [connection, setConnection] = useState<Connection>();
  const [busy, setBusy] = useState(true);
  const [error, setError] = useState("");
  const version = useRef(0);

  const update = useCallback(async (action: () => Promise<Connection>, clear = false) => {
    const current = ++version.current;
    if (clear) setConnection(undefined);
    setBusy(true);
    setError("");
    try {
      const result = await action();
      if (current === version.current) setConnection(result);
    } catch (caught) {
      if (current !== version.current) return;
      if (code(caught) === "DENIED") setConnection({});
      setError(message(caught));
    } finally {
      if (current === version.current) setBusy(false);
    }
  }, []);

  useEffect(() => {
    void update(restore);
    return () => {
      version.current++;
    };
  }, [update]);

  const recheck = useCallback(() => void update(restore, true), [update]);
  useEffect(() => {
    if (!connection || !("owner" in connection)) return;
    const visible = () => {
      if (document.visibilityState === "visible") recheck();
    };
    const timer = window.setTimeout(
      recheck,
      Math.min(2147483647, Math.max(0, connection.expires - Date.now()))
    );
    document.addEventListener("visibilitychange", visible);
    return () => {
      window.clearTimeout(timer);
      document.removeEventListener("visibilitychange", visible);
    };
  }, [connection, recheck]);

  function submit(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault();
    const form = event.currentTarget;
    const fields = new FormData(form);
    const origin = connection?.origin;
    if (!origin) return void update(() => connect(String(fields.get("origin")).trim()));
    form.reset();
    void update(() =>
      signIn(origin, String(fields.get("username")).trim(), String(fields.get("password")))
    );
  }

  const signOut = () => void update(logout, true);
  if (connection && "owner" in connection)
    return <Reader account={connection} signOut={signOut} recheck={recheck} />;

  const title = connection?.origin ? messages.signIn : "Connect to Server";
  return (
    <main className="auth">
      <PageTitle page={title} />
      <div className="auth-panel">
        <div className="wordmark">
          <img src={logo} alt="" />
          Milestones
        </div>
        {error && <p role="alert">{error}</p>}
        {!connection ? (
          busy ? (
            <p role="status">{messages.checking}</p>
          ) : (
            <>
              <button type="button" className="control" onClick={() => void update(restore)}>
                {messages.retry}
              </button>
              <button type="button" className="text-button" onClick={signOut}>
                {messages.signOut}
              </button>
            </>
          )
        ) : (
          <>
            <h1>{title}</h1>
            {connection.localOnly && (
              <p role="alert">Signed out on this device. Couldn’t confirm server sign-out.</p>
            )}
            <form key={title} method="post" onSubmit={submit}>
              <fieldset disabled={busy}>
                {connection.origin ? (
                  <>
                    <p>{connection.origin}</p>
                    <label>
                      Username
                      <input
                        name="username"
                        autoComplete="username"
                        autoCapitalize="none"
                        spellCheck={false}
                        required
                      />
                    </label>
                    <label>
                      Password
                      <input
                        name="password"
                        type="password"
                        autoComplete="current-password"
                        required
                      />
                    </label>
                  </>
                ) : (
                  <label>
                    Server URL
                    <input
                      name="origin"
                      type="url"
                      autoCapitalize="none"
                      spellCheck={false}
                      placeholder="https://milestones.example.com"
                      required
                    />
                  </label>
                )}
                <button type="submit" className="primary">
                  {busy ? messages.working : title}
                </button>
                {connection.origin && (
                  <button
                    type="button"
                    className="text-button"
                    onClick={() => {
                      setError("");
                      setConnection({});
                    }}
                  >
                    Change Server
                  </button>
                )}
              </fieldset>
            </form>
          </>
        )}
      </div>
    </main>
  );
}

type Selection = { project?: { id: string; title: string }; offset: number };

function Reader({
  account,
  signOut,
  recheck,
}: {
  account: Account;
  signOut: () => void;
  recheck: () => void;
}) {
  const [selection, select] = useState<Selection>({ offset: 0 });
  const [page, setPage] = useState<Awaited<ReturnType<typeof read>> | null>();
  const { project, offset } = selection;
  const title = project?.title ?? "Projects";

  useEffect(() => {
    let active = true;
    setPage(undefined);
    const { project, offset } = selection;
    void read(account, offset, project?.id).then(
      (result) => {
        if (!active) return;
        if (offset > 0 && !result.items.length) select({ project, offset: 0 });
        else setPage(result);
      },
      (error: unknown) => {
        if (!active) return;
        if (["DENIED", "STALE", "STORAGE"].includes(code(error) ?? "")) recheck();
        else setPage(null);
      }
    );
    return () => {
      active = false;
    };
  }, [account, recheck, selection]);

  return (
    <main className="content android-reader">
      <PageTitle page={title} />
      <header className="page-header">
        <div>
          <strong>{account.displayName}</strong>
          <p>{account.origin}</p>
        </div>
        <button type="button" className="control" onClick={signOut}>
          {messages.signOut}
        </button>
      </header>
      {project && (
        <button type="button" className="text-button" onClick={() => select({ offset: 0 })}>
          Back to Projects
        </button>
      )}
      <div className="section-heading">
        <h1>{title}</h1>
        <button
          type="button"
          className="control"
          disabled={page === undefined}
          onClick={() => select({ ...selection })}
        >
          Refresh
        </button>
      </div>
      {page === undefined && <p role="status">Loading…</p>}
      {page === null && (
        <p role="alert">Couldn’t load {project ? "tasks" : "projects"}. Try refreshing.</p>
      )}
      {page?.total === 0 && <p className="empty">{project ? "No tasks" : "No active projects"}</p>}
      {page?.kind === "projects" &&
        page.items.map((row) => (
          <button
            key={row.id}
            type="button"
            className="project-card"
            onClick={() => select({ project: row, offset: 0 })}
          >
            <strong>{row.title}</strong>
            <StatusPill status={projectStatus[row.status]} />
          </button>
        ))}
      {page?.kind === "tasks" &&
        page.items.map((row) => (
          <article key={row.id} className="task-card">
            <h2>{row.title}</h2>
            <StatusPill status={taskStatus[row.status]} />
            {row.end && <small>{formatDate(row.end)}</small>}
          </article>
        ))}
      {page && page.total > 20 && (
        <nav className="section-heading" aria-label="Pages">
          <button
            type="button"
            className="control"
            disabled={!offset}
            onClick={() => select({ project, offset: offset - 20 })}
          >
            Previous
          </button>
          <span>
            Page {offset / 20 + 1} of {Math.ceil(page.total / 20)}
          </span>
          <button
            type="button"
            className="control"
            disabled={offset + 20 >= page.total}
            onClick={() => select({ project, offset: offset + 20 })}
          >
            Next
          </button>
        </nav>
      )}
    </main>
  );
}
