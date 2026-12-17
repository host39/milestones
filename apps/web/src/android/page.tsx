import {
  type Account,
  type Connection,
  code,
  connect,
  logout,
  message,
  needsSession,
  read,
  restore,
  signIn,
  type Task,
  watch,
} from "@web/android/api";
import { StatusEditor } from "@web/android/status";
import { messages } from "@web/auth/messages";
import { PageTitle } from "@web/components/Layout/PageTitle";
import { projectStatus, taskStatus } from "@web/planning/lists";
import { StatusPill } from "@web/workspace/controls";
import { formatDate } from "@web/workspace/model";
import {
  type ReactElement,
  type SubmitEvent,
  useCallback,
  useEffect,
  useRef,
  useState,
} from "react";

const logo = new URL("../../../../docs/brand/logo/svg/milestones-icon.svg", import.meta.url).href;

function session(connection?: Connection) {
  return connection && "owner" in connection ? { account: connection } : { guest: connection };
}

export default function Android() {
  const [connection, setConnection] = useState<Connection>();
  const { account, guest } = session(connection);
  const [busy, setBusy] = useState(true);
  const [error, setError] = useState("");
  const [hidden, setHidden] = useState(document.hidden);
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
  const verify = useCallback(() => void update(restore), [update]);
  useEffect(() => {
    const hide = () => setHidden(true);
    const visible = () => {
      if (document.hidden) return hide();
      if (account) verify();
      setHidden(false);
    };
    const show = (event: PageTransitionEvent) => {
      if (event.persisted) visible();
    };
    const timer =
      account && !hidden
        ? window.setTimeout(verify, Math.min(2147483647, Math.max(0, account.expires - Date.now())))
        : undefined;
    document.addEventListener("visibilitychange", visible);
    window.addEventListener("pagehide", hide);
    window.addEventListener("pageshow", show);
    return () => {
      window.clearTimeout(timer);
      document.removeEventListener("visibilitychange", visible);
      window.removeEventListener("pagehide", hide);
      window.removeEventListener("pageshow", show);
    };
  }, [account, hidden, verify]);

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
  const title = guest?.origin ? messages.signIn : "Connect to Server";
  const auth = (
    <main className="auth">
      <PageTitle page={title} />
      <div className="auth-panel">
        <div className="wordmark">
          <img src={logo} alt="" />
          Milestones
        </div>
        {error && <p role="alert">{error}</p>}
        {!guest ? (
          busy || hidden ? (
            <p role="status">{messages.checking}</p>
          ) : (
            <>
              <button type="button" className="control" onClick={verify}>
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
            {guest.localOnly && (
              <p role="alert">Signed out on this device. Couldn’t confirm server sign-out.</p>
            )}
            <form key={title} method="post" onSubmit={submit}>
              <fieldset disabled={busy}>
                {guest.origin ? (
                  <>
                    <p>{guest.origin}</p>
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
                {guest.origin && (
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
  if (!account) return auth;
  return (
    <Reader
      key={`${account.origin}/${account.owner}`}
      account={account}
      signOut={signOut}
      recheck={recheck}
      verify={verify}
      checking={busy || error || hidden ? auth : null}
    />
  );
}

type Selection = { project?: { id: string; title: string }; offset: number };

function Reader({
  account,
  checking,
  signOut,
  recheck,
  verify,
}: {
  account: Account;
  checking: ReactElement | null;
  signOut: () => void;
  recheck: () => void;
  verify: () => void;
}) {
  const [selection, select] = useState<Selection>({ offset: 0 });
  const [page, setPage] = useState<Awaited<ReturnType<typeof read>> | null>();
  const [editing, edit] = useState<{ project: string; task: Task }>();
  const [unavailable, setUnavailable] = useState(false);
  const [dirty, setDirty] = useState(false);
  const failures = useRef(0);
  const verified = !checking;
  const { project, offset } = selection;
  const title = project?.title ?? "Projects";

  useEffect(() => {
    if (verified && !unavailable)
      return watch(
        account,
        () => setDirty(true),
        verify,
        () => setUnavailable(true)
      );
  }, [account, verified, unavailable, verify]);

  // A page read covers only changes received before it began. Coalesce newer
  // events until the read settles and any conditional edit has closed.
  useEffect(() => {
    if (!verified || editing || page === undefined || (!dirty && page !== null)) return;
    const reload = () => select((current) => ({ ...current }));
    if (page) return reload();
    const timer = window.setTimeout(reload, Math.min(30000, 1000 * 2 ** failures.current));
    return () => window.clearTimeout(timer);
  }, [dirty, editing, page, verified]);

  useEffect(() => {
    let active = true;
    setPage(undefined);
    if (!verified || editing) return;
    setDirty(false);
    const { project, offset } = selection;
    void read(account, offset, project?.id).then(
      (result) => {
        if (!active) return;
        failures.current = 0;
        if (offset > 0 && !result.items.length) select({ project, offset: 0 });
        else setPage(result);
      },
      (error: unknown) => {
        if (!active) return;
        if (needsSession(error)) recheck();
        else {
          failures.current++;
          setPage(null);
        }
      }
    );
    return () => {
      active = false;
    };
  }, [account, editing, recheck, selection, verified]);

  const content = checking ?? (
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
      {unavailable && (
        <p role="status">Live updates unavailable. Use Refresh to check for changes.</p>
      )}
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
            <button
              type="button"
              className="control"
              aria-label={`Edit Status for ${row.title}, ${taskStatus[row.status]}`}
              onClick={() => edit({ project: page.project, task: row })}
            >
              <StatusPill status={taskStatus[row.status]} />
            </button>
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
  return (
    <>
      {content}
      {editing && (
        <StatusEditor
          account={account}
          project={editing.project}
          initial={editing.task}
          verified={verified}
          recheck={recheck}
          close={() => edit(undefined)}
        />
      )}
    </>
  );
}
