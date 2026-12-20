import { ReaderShell, Wordmark } from "@web/android/account";
import {
  type Account,
  type Acknowledgement,
  type Connection,
  code,
  connect,
  type Editable,
  type EditTarget,
  type Layout,
  logout,
  message,
  needsSession,
  pageSize,
  read,
  restore,
  type SavedTable,
  signIn,
  signInOidc,
  viewLists,
  watch,
} from "@web/android/api";
import { StatusBoard, useBoardMove } from "@web/android/board";
import { DetailsEditor } from "@web/android/details";
import { AddButton, QuickAdd, useQuickAdd } from "@web/android/quick-add";
import { ProjectRoadmap, RoadmapEditor, useRoadmapDates } from "@web/android/roadmap";
import { ProjectTable } from "@web/android/table";
import type { CreationReview } from "@web/assistant/panel";
import { messages } from "@web/auth/messages";
import { PageTitle } from "@web/components/Layout/PageTitle";
import { ConnectionStatus } from "@web/planning/connection";
import { projectStatus, taskStatus } from "@web/planning/lists";
import { StatusPill } from "@web/workspace/controls";
import { formatDate } from "@web/workspace/model";
import { ProjectDeadline } from "@web/workspace/project-deadline";
import {
  type Dispatch,
  type ReactElement,
  type SetStateAction,
  type SubmitEvent,
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { flushSync } from "react-dom";

function session(connection?: Connection) {
  return connection && "owner" in connection ? { account: connection } : { guest: connection };
}

function SignInForm({
  title,
  guest,
  busy,
  retry,
  update,
  changeServer,
}: {
  title: string;
  guest: Exclude<Connection, Account>;
  busy: boolean;
  retry: () => void;
  update: (action: () => Promise<Connection>) => Promise<void>;
  changeServer: () => void;
}) {
  const password = guest.password !== false;
  function submit(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault();
    const form = event.currentTarget;
    const fields = new FormData(form);
    const origin = guest.origin;
    if (!origin) return void update(() => connect(String(fields.get("origin")).trim()));
    form.reset();
    void update(() =>
      signIn(origin, String(fields.get("username")).trim(), String(fields.get("password")))
    );
  }

  return (
    <>
      <h1>{title}</h1>
      {guest.localOnly && (
        <p role="alert">Signed out on this device. Couldn’t confirm server sign-out.</p>
      )}
      <form key={title} method="post" onSubmit={submit}>
        <fieldset disabled={busy}>
          {guest.origin && <p>{guest.origin}</p>}
          {guest.origin && guest.loginUnavailable && (
            <>
              <p role="alert">Couldn’t load sign-in options for this server.</p>
              <button type="button" className="control" onClick={retry}>
                {messages.retry}
              </button>
            </>
          )}
          {guest.origin ? (
            password && (
              <>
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
                  <input name="password" type="password" autoComplete="current-password" required />
                </label>
              </>
            )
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
          {(!guest.origin || password) && (
            <button type="submit" className="primary">
              {busy ? messages.working : title}
            </button>
          )}
          {guest.origin && guest.oidc && (
            <button
              type="button"
              className={password ? "control" : "primary"}
              onClick={() => {
                const origin = guest.origin;
                if (origin) void update(() => signInOidc(origin));
              }}
            >
              {busy ? messages.working : `Sign In With ${guest.oidc}`}
            </button>
          )}
          {guest.origin && (
            <button type="button" className="text-button" onClick={changeServer}>
              Change Server
            </button>
          )}
        </fieldset>
      </form>
    </>
  );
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
    const hide = () => flushSync(() => setHidden(true));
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

  const signOut = () => void update(logout, true);
  const title = guest?.origin ? messages.signIn : "Connect to Server";
  const auth = (
    <main className="auth">
      <PageTitle page={title} />
      <div className="auth-panel">
        <Wordmark />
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
          <SignInForm
            title={title}
            guest={guest}
            busy={busy}
            retry={verify}
            update={update}
            changeServer={() => {
              setError("");
              setConnection({});
            }}
          />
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

type Item = { id: string; title: string };
type Selection = {
  project?: Item;
  goal?: Item;
  goals?: boolean;
  offset: number;
  layout?: Layout;
  view?: string;
  saved?: Acknowledgement;
  taskCheck?: Editable;
  revision?: string;
  notice?: string;
};
type Page = Awaited<ReturnType<typeof read>>;
type Select = (selection: Selection) => void;

function DirectoryNav({
  selection: { goal, goals },
  select,
}: {
  selection: Selection;
  select: Select;
}) {
  return (
    <nav className="section-heading" aria-label="Planning">
      <button
        type="button"
        className="control"
        aria-pressed={Boolean(goals)}
        onClick={() => select({ goals: true, offset: 0 })}
      >
        Goals
      </button>
      <button
        type="button"
        className="control"
        aria-pressed={!goals && !goal}
        onClick={() => select({ offset: 0 })}
      >
        All Projects
      </button>
      <button
        type="button"
        className="control"
        aria-pressed={goal?.id === "unassigned"}
        onClick={() =>
          select({ goal: { id: "unassigned", title: "Unassigned Projects" }, offset: 0 })
        }
      >
        Unassigned
      </button>
    </nav>
  );
}

function directory(page?: Page | null) {
  return page?.kind === "goals" || page?.kind === "projects";
}

function canCreate(page: Page | null | undefined, dirty: boolean) {
  return page?.kind === "tasks" || (!dirty && directory(page));
}

function DirectoryCards({
  page,
  goal,
  select,
}: {
  page?: Page | null;
  goal?: Item;
  select: Select;
}) {
  return (
    <>
      {page?.kind === "goals" &&
        page.items.map((row) => (
          <button
            key={row.id}
            type="button"
            className="project-card"
            onClick={() => select({ goal: row, offset: 0 })}
          >
            <strong>{row.title}</strong>
          </button>
        ))}
      {page?.kind === "projects" &&
        page.items.map((row) => (
          <button
            key={row.id}
            type="button"
            className="project-card"
            onClick={() => select({ goal, project: row, offset: 0 })}
          >
            <strong>{row.title}</strong>
            <StatusPill status={projectStatus[row.status]} />
            {row.end && <ProjectDeadline date={row.end} status={row.status} />}
          </button>
        ))}
    </>
  );
}

function staleTask(page: SavedTable, task: Editable) {
  // Saving can change membership or put the task on a different page.
  const row = page.items.find((item) => item.id === task.id);
  return (
    !!row &&
    (BigInt(row.revision) < BigInt(task.revision) ||
      (row.revision === task.revision &&
        (row.title !== task.title || row.status !== task.status || row.priority !== task.priority)))
  );
}

function stale(page: Page, { revision, saved, taskCheck }: Selection) {
  if (page.kind !== "board" && page.kind !== "roadmap" && page.kind !== "table") return false;
  if (revision && BigInt(page.view.revision) < BigInt(revision)) return true;
  if (page.kind === "table") return taskCheck ? staleTask(page, taskCheck) : false;
  if (page.kind !== "roadmap" || !saved) return false;
  // A date filter can legitimately remove the edited task from this view.
  const row = page.items.find((item) => item.id === saved.id);
  if (!row) return false;
  return (
    BigInt(row.revision) < BigInt(saved.taskRevision) ||
    (row.revision === saved.taskRevision &&
      page.view.revision === saved.viewRevision &&
      (row.start !== saved.start || row.end !== saved.end))
  );
}

function lastPage(page: Page, selection: Selection): Selection {
  if (page.kind !== "table") return { ...selection, offset: 0 };
  const offset = Math.max(0, Math.floor((page.total - 1) / pageSize) * pageSize);
  return { ...selection, offset, revision: page.view.revision };
}

function sameScope(previous: Selection, current: Selection) {
  return (
    previous.goals === current.goals &&
    previous.goal?.id === current.goal?.id &&
    previous.project?.id === current.project?.id &&
    previous.layout === current.layout &&
    previous.view === current.view &&
    previous.offset === current.offset
  );
}

function useReaderPage({
  account,
  selection,
  select,
  verified,
  online,
  editing,
  drafting,
  moving,
  recheck,
  verify,
}: {
  account: Account;
  selection: Selection;
  select: Dispatch<SetStateAction<Selection>>;
  verified: boolean;
  online: boolean;
  editing: boolean;
  drafting: boolean;
  moving: boolean;
  recheck: () => void;
  verify: () => void;
}) {
  const [snapshot, setSnapshot] = useState<{
    account: Account;
    selection: Selection;
    page: Page | null;
    large?: boolean;
  }>();
  const page =
    snapshot?.selection === selection && snapshot.account === account ? snapshot.page : undefined;
  const [unavailable, setUnavailable] = useState(false);
  const [dirty, setDirty] = useState(false);
  const connected = verified && online;
  const failures = useRef(0);
  const mounted = useRef<Account | undefined>(undefined);
  useLayoutEffect(() => {
    mounted.current = account;
    return () => {
      mounted.current = undefined;
    };
  }, [account]);
  const sessionError = useCallback(
    (error: unknown) => {
      if (!needsSession(error)) return false;
      if (mounted.current === account) recheck();
      return true;
    },
    [account, recheck]
  );
  useEffect(() => {
    if (connected && !unavailable)
      return watch(
        account,
        () => setDirty(true),
        verify,
        () => setUnavailable(true)
      );
  }, [account, connected, unavailable, verify]);

  // A page read covers only changes received before it began. Coalesce newer
  // events until the read settles and any conditional edit has closed.
  useEffect(() => {
    if (!connected || drafting || moving || page === undefined || (!dirty && page !== null)) return;
    if (selection.layout && !page) return;
    const reload = () => select((current) => ({ ...current }));
    if (page) return reload();
    const timer = window.setTimeout(reload, Math.min(30000, 1000 * 2 ** failures.current));
    return () => window.clearTimeout(timer);
  }, [dirty, drafting, moving, page, select, selection.layout, connected]);

  useEffect(() => {
    let active = true;
    if (!verified) {
      setSnapshot(undefined);
      return;
    }
    if (!online || editing || moving) return;
    setDirty(false);
    const { project, goal, goals, offset, layout, view } = selection;
    void read(account, { offset, project: project?.id, goal: goal?.id, goals, layout, view }).then(
      (result) => {
        if (!active) return;
        if (stale(result, selection)) return setSnapshot({ account, selection, page: null });
        failures.current = 0;
        if (offset > 0 && !result.items.length) select(lastPage(result, selection));
        else setSnapshot({ account, selection, page: result });
      },
      (error: unknown) => {
        // Native may have cleared this session even after we stopped reading.
        if (sessionError(error) || !active || mounted.current !== account) return;
        failures.current++;
        setSnapshot({ account, selection, page: null, large: code(error) === "LARGE" });
      }
    );
    return () => {
      active = false;
    };
  }, [account, editing, moving, online, select, selection, sessionError, verified]);

  // Keep the view mounted during reloads to preserve scroll and focus.
  const savedView =
    snapshot?.account === account &&
    (snapshot.page?.kind === "board" ||
      snapshot.page?.kind === "roadmap" ||
      snapshot.page?.kind === "table") &&
    snapshot.page.kind === selection.layout &&
    snapshot.page.view.id === selection.view &&
    snapshot.page.view.projectId === selection.project?.id &&
    snapshot.selection.offset === selection.offset
      ? snapshot.page
      : undefined;
  const currentRoadmap =
    page === null ? null : !dirty && page?.kind === "roadmap" ? page : undefined;
  return {
    page:
      !online && snapshot?.account === account && sameScope(snapshot.selection, selection)
        ? snapshot.page
        : page,
    ready: connected && canCreate(page, dirty),
    sessionError,
    unavailable,
    savedView,
    currentRoadmap,
    large: page === null && snapshot?.large,
    busy: moving || !online || page !== savedView || dirty,
  };
}

function TaskCards({ page, edit }: { page?: Page | null; edit: (target: EditTarget) => void }) {
  return (
    <>
      {page?.kind === "tasks" &&
        page.items.map((row) => (
          <article key={row.id} className="task-card">
            <h2>{row.title}</h2>
            <button
              type="button"
              className="control"
              aria-label={`Edit Task Details for ${row.title}, ${taskStatus[row.status]}`}
              onClick={() => edit({ kind: "Task", project: page.project, initial: row })}
            >
              <StatusPill status={taskStatus[row.status]} />
            </button>
            {row.end && <small>{formatDate(row.end)}</small>}
          </article>
        ))}
    </>
  );
}

function Pagination({
  total,
  selection,
  select,
  revision,
  busy = false,
}: {
  total: number;
  selection: Selection;
  select: Select;
  revision?: string;
  busy?: boolean;
}) {
  if (total <= pageSize) return null;
  const { offset } = selection;
  return (
    <nav className="section-heading" aria-label="Pages">
      <button
        type="button"
        className="control"
        disabled={!offset || busy}
        onClick={() => select({ ...selection, revision, offset: offset - pageSize })}
      >
        Previous
      </button>
      <span>
        Page {offset / pageSize + 1} of {Math.ceil(total / pageSize)}
      </span>
      <button
        type="button"
        className="control"
        disabled={offset + pageSize >= total || busy}
        onClick={() => select({ ...selection, revision, offset: offset + pageSize })}
      >
        Next
      </button>
    </nav>
  );
}

const empty = {
  tables: "No saved Tables. Use Tasks to see this project.",
  roadmaps: "No saved Roadmaps. Use Tasks to see this project.",
  boards: "No unfiltered Status Boards with manual order. Use Tasks to see this project.",
  goals: "No goals yet",
  projects: "No active projects",
  tasks: "No tasks",
};
const viewNames = { table: "Tables", board: "Boards", roadmap: "Roadmaps" } as const;

function ProjectViews({
  selection,
  select,
  page,
  moving,
  add,
}: {
  selection: Selection;
  select: Select;
  page?: Page | null;
  moving: boolean;
  add: ReactElement;
}) {
  const { project, goal } = selection;
  return (
    <>
      {project && (
        <nav aria-label="Project Views" className="section-heading">
          {selection.layout && (
            <button
              type="button"
              className="control"
              disabled={moving}
              onClick={() => select({ project, goal, offset: 0 })}
            >
              Tasks
            </button>
          )}
          {(["table", "board", "roadmap"] as const).map(
            (layout) =>
              (selection.layout !== layout || selection.view) && (
                <button
                  type="button"
                  className="control"
                  disabled={moving}
                  key={layout}
                  onClick={() => select({ project, goal, layout, offset: 0 })}
                >
                  {viewNames[layout]}
                </button>
              )
          )}
          {page?.kind === "tasks" && add}
        </nav>
      )}
      {(page?.kind === "tables" || page?.kind === "boards" || page?.kind === "roadmaps") &&
        page.items.map((row) => (
          <button
            type="button"
            className="project-card"
            key={row.id}
            onClick={() => select({ ...selection, view: row.id, offset: 0 })}
          >
            <strong>{row.title}</strong>
          </button>
        ))}
    </>
  );
}

function PageStatus({
  page,
  selection,
  unavailable,
  large,
}: {
  page?: Page | null;
  selection: Selection;
  unavailable: boolean;
  large?: boolean;
}) {
  if (large)
    return (
      <p role="alert">
        Use Tasks for projects with more than 100 views or views with more than 100 tasks.
      </p>
    );
  const list = selection.layout
    ? viewLists[selection.layout]
    : selection.project
      ? "tasks"
      : selection.goals
        ? "goals"
        : "projects";
  return (
    <>
      {unavailable && (
        <p role="status">Live updates unavailable. Use Refresh to check for changes.</p>
      )}
      {page === undefined && <p role="status">Loading…</p>}
      {page === null && <p role="alert">Couldn’t load {list}. Try refreshing.</p>}
      {!selection.view && page?.total === 0 && <p className="empty">{empty[list]}</p>}
    </>
  );
}

function useViewActions(
  account: Account,
  recheck: () => void,
  selection: Selection,
  select: Dispatch<SetStateAction<Selection>>
) {
  const { moving: boardMove, move } = useBoardMove(account, recheck, (revision, notice) => {
    select((current) => (current === selection ? { ...current, revision, notice } : current));
  });
  const dates = useRoadmapDates(account, recheck, (revision, saved) => {
    select((current) =>
      current === selection ? { ...current, revision, saved: saved ?? current.saved } : current
    );
  });
  return { moving: boardMove || dates.saving, move, dates };
}

function useNetwork(verify: () => void) {
  const [network, setNetwork] = useState({ online: navigator.onLine });
  useEffect(() => {
    function update() {
      flushSync(() => {
        setNetwork({ online: navigator.onLine });
        if (navigator.onLine) verify();
      });
    }
    window.addEventListener("offline", update);
    window.addEventListener("online", update);
    return () => {
      window.removeEventListener("offline", update);
      window.removeEventListener("online", update);
    };
  }, [verify]);
  return network;
}

function PageHeading({
  title,
  add,
  edit,
  page,
  refresh,
  moving,
}: {
  title: string;
  add: ReactElement;
  edit?: ReactElement;
  page?: Page | null;
  refresh: () => void;
  moving: boolean;
}) {
  return (
    <div className="section-heading">
      <h1>{title}</h1>
      {directory(page) && add}
      {edit}
      <button
        type="button"
        className="control"
        disabled={page === undefined || moving}
        onClick={refresh}
      >
        Refresh
      </button>
    </div>
  );
}

function EditEntry({
  selection: { project, goal },
  edit,
  disabled,
}: {
  selection: Selection;
  edit: (target: EditTarget) => void;
  disabled: boolean;
}) {
  const target: EditTarget | undefined = project
    ? { kind: "Project", id: project.id, goal: goal?.id }
    : goal && goal.id !== "unassigned"
      ? { kind: "Goal", id: goal.id }
      : undefined;
  if (!target) return null;
  return (
    <button type="button" className="control" disabled={disabled} onClick={() => edit(target)}>
      {`Edit ${target.kind}`}
    </button>
  );
}

function edited(selection: Selection, target: EditTarget, latest?: Editable): Selection {
  const next = { ...selection, notice: undefined };
  if (!latest) return next;
  if (target.kind === "Task")
    return target.tableRevision && selection.layout === "table"
      ? { ...next, revision: target.tableRevision, taskCheck: latest }
      : next;
  const field = target.kind === "Project" ? "project" : "goal";
  if (selection[field]?.id === latest.id) next[field] = { id: latest.id, title: latest.title };
  return next;
}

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
  const [editing, edit] = useState<EditTarget>();
  const network = useNetwork(verify);
  const { online } = network;
  const { moving, move, dates } = useViewActions(account, recheck, selection, select);
  const add = useQuickAdd(selection, refreshPage);
  const { project, goal, goals } = selection;
  const verified = !checking;
  const { page, ready, unavailable, savedView, currentRoadmap, large, busy, sessionError } =
    useReaderPage({
      moving,
      account,
      selection,
      select,
      verified,
      online,
      editing: Boolean(editing),
      drafting: Boolean(editing) || add.taskDraft,
      recheck,
      verify,
    });
  const title = project?.title ?? goal?.title ?? (goals ? "Goals" : "Projects");
  function refreshPage() {
    if (online) select((current) => ({ ...current, notice: undefined }));
  }

  function backToProjects() {
    select({ goal, offset: 0 });
  }

  function creationReview(): CreationReview | undefined {
    if (!ready || editing || add.open || add.draft) return;
    return {
      [add.target.kind]: (title: string) =>
        navigator.onLine && !document.hidden && add.reviewTitle(title),
    };
  }

  const addButton = <AddButton draft={add} ready={ready} />;
  const content = (
    <ReaderShell
      online={online}
      project={project}
      goal={goal}
      view={savedView?.view}
      reviewCreation={creationReview()}
      refresh={refreshPage}
      recheck={recheck}
      account={account}
      checking={checking}
      title={title}
      signOut={signOut}
    >
      {!online && <ConnectionStatus availability={{ status: "offline" }} />}
      <fieldset disabled={!online} className="contents">
        {project && (
          <button type="button" className="text-button" disabled={moving} onClick={backToProjects}>
            Back to Projects
          </button>
        )}
        {!project && <DirectoryNav selection={selection} select={select} />}
        <PageHeading
          title={title}
          add={addButton}
          edit={<EditEntry selection={selection} edit={edit} disabled={page == null || moving} />}
          page={page}
          refresh={refreshPage}
          moving={moving}
        />
        <ProjectViews
          selection={selection}
          select={select}
          page={page}
          moving={moving}
          add={addButton}
        />
        {selection.notice && !moving && <p role="alert">{selection.notice}</p>}
        <PageStatus page={page} selection={selection} unavailable={unavailable} large={large} />
        {savedView?.kind === "table" && (
          <>
            <ProjectTable
              account={account}
              table={savedView}
              busy={busy}
              edit={edit}
              sessionError={sessionError}
            />
            <Pagination
              total={savedView.total}
              selection={selection}
              select={select}
              revision={savedView.view.revision}
              busy={busy}
            />
          </>
        )}
        {savedView?.kind === "board" && <StatusBoard board={savedView} busy={busy} move={move} />}
        {savedView?.kind === "roadmap" && (
          <ProjectRoadmap roadmap={savedView} busy={busy} editor={dates} />
        )}
        <DirectoryCards page={page} goal={goal} select={select} />
        <TaskCards page={page} edit={edit} />
        {page && !selection.layout && (
          <Pagination total={page.total} selection={selection} select={select} />
        )}
      </fieldset>
      <RoadmapEditor current={currentRoadmap} editor={dates} online={online} />
    </ReaderShell>
  );
  return (
    <>
      {content}
      {add.open && (
        <QuickAdd
          {...add}
          account={account}
          verified={verified}
          online={online}
          ready={ready}
          retry={page === null ? refreshPage : undefined}
          recheck={verify}
        />
      )}
      {editing && (
        <DetailsEditor
          account={account}
          target={editing}
          network={network}
          verified={verified}
          sessionError={sessionError}
          close={(latest) => {
            edit(undefined);
            select((current) => edited(current, editing, latest));
          }}
        />
      )}
    </>
  );
}
