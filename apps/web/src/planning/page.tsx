import type { GoalDto, ProjectDto, ViewDto } from "@milestones/contracts";
import type { UserResponse } from "@rsauth/contracts";
import { browserAssistant } from "@web/assistant/api";
import { Assistant, type CreationReview } from "@web/assistant/panel";
import { messages } from "@web/auth/messages";
import { PageTitle } from "@web/components/Layout/PageTitle";
import { readAppearance, saveAppearance, useAppearance } from "@web/planning/appearance";
import { Backup, type BackupAccess } from "@web/planning/backup";
import { usePlanningChanges } from "@web/planning/changes";
import { Comparison, readTaskSelection } from "@web/planning/comparison";
import {
  ConnectionStatus,
  type PlanningAvailability,
  planningAvailability,
} from "@web/planning/connection";
import { Create, type Kind, type TaskGroup } from "@web/planning/create";
import { type ComparisonScope, type PlanningConnection, usePlanning } from "@web/planning/data";
import { HabitsProvider } from "@web/planning/habits-session";
import { type HomeDirectory, type HomeLease, readHome, saveHome } from "@web/planning/home-cache";
import { Goals, Projects, Tree } from "@web/planning/lists";
import { OpenTasks } from "@web/planning/open-tasks";
import { ProjectViews } from "@web/planning/project-views";
import { PlanningSearch } from "@web/planning/search";
import { ProjectShareAction } from "@web/planning/share-project";
import { SharedProjectList } from "@web/planning/shared-project-list";
import { tableSliceFilter } from "@web/planning/table-slice";
import { type TaskEdit, TaskEditor } from "@web/planning/task-editor";
import { TaskPermalink } from "@web/planning/task-permalink";
import { planningProjectUrl } from "@web/planning/view-path";
import { Modal } from "@web/workspace/controls";
import { Appearance, type AppearanceSettings, Shortcuts } from "@web/workspace/dialogs";
import { AccountMenu, goalUrl } from "@web/workspace/navigation";
import { Layers, Plus, RefreshCw } from "lucide-react";
import { useCallback, useEffect, useLayoutEffect, useMemo, useState } from "react";
import { Link, useLocation, useMatch, useNavigate, useSearchParams } from "react-router-dom";

const logo = new URL("../../../../docs/brand/logo/svg/milestones-icon.svg", import.meta.url).href;

type Props = {
  account: Pick<UserResponse, "id" | "displayName" | "username" | "email">;
  lease?: HomeLease;
  logoutFailed: boolean;
  signOut: () => void;
  recheck: () => void;
  recheckStream: () => void;
  connection: PlanningConnection;
  getConnection: () => PlanningConnection;
};

export default function Planning(props: Props) {
  const changes = usePlanningChanges(props.recheckStream, props.connection.phase === "verified");
  const { pathname } = useLocation();
  const assistant = useMemo(() => browserAssistant(props.account.id), [props.account.id]);
  const viewRoute = useMatch("/projects/:projectId/views/:viewId")?.params;
  const landing = useMatch("/projects/:projectId")?.params;
  const projectId = viewRoute?.projectId ?? landing?.projectId;
  const goalId = useMatch("/goals/:goalId")?.params.goalId;
  const taskId = useMatch("/tasks/:taskId")?.params.taskId;
  const [appearance, setAppearance] = useState(readAppearance);
  useAppearance(appearance);
  return (
    <HabitsProvider>
      <Page
        key={pathname}
        {...props}
        assistant={assistant}
        lease={pathname === "/" ? props.lease : undefined}
        changes={changes}
        projectId={projectId}
        viewId={viewRoute?.viewId}
        goalId={goalId}
        taskId={taskId}
        home={pathname === "/"}
        comparing={pathname === "/selection"}
        appearance={appearance}
        setAppearance={setAppearance}
      />
    </HabitsProvider>
  );
}

// A cached directory can fill the lists, never the editable planning model.
function useHome(lease: HomeLease | undefined, data: ReturnType<typeof usePlanning>["data"]) {
  const [recent, setRecent] = useState<{ lease: HomeLease; directory: HomeDirectory }>();
  useEffect(() => {
    if (!lease) return;
    if (data) {
      void saveHome(lease, data.proven ? data : undefined);
      return;
    }
    let active = true;
    void readHome(lease).then((directory) => {
      if (active && directory) setRecent({ lease, directory });
    });
    return () => {
      active = false;
    };
  }, [lease, data]);
  const directory = !data && recent?.lease === lease ? recent?.directory : undefined;
  return { recent: directory, loaded: Boolean(data || directory) };
}

function AccountDetails({ account }: Pick<Props, "account">) {
  return (
    <section>
      <h3>Account</h3>
      <dl className="detail-fields account-fields">
        <div>
          <dt>Display Name</dt>
          <dd>{account.displayName}</dd>
        </div>
        <div>
          <dt>Username</dt>
          <dd>{account.username}</dd>
        </div>
        <div>
          <dt>Account ID</dt>
          <dd>{account.id}</dd>
        </div>
        {account.email && (
          <div>
            <dt>Verified Email</dt>
            <dd>{account.email}</dd>
          </div>
        )}
      </dl>
    </section>
  );
}

function Settings({
  account,
  appearance,
  setAppearance,
  backup,
  close,
}: Pick<Props, "account"> & {
  appearance: AppearanceSettings;
  setAppearance: (settings: AppearanceSettings) => void;
  backup: BackupAccess;
  close: () => void;
}) {
  const [mode, setMode] = useState<"export" | "import">();
  const verified = backup.connection.phase === "verified";
  if (mode)
    return (
      <Backup
        {...backup}
        owner={account.id}
        username={account.username}
        mode={mode}
        close={() => setMode(undefined)}
      />
    );
  return (
    <Modal title="Settings" variant="small-dialog" close={close}>
      <div className="dialog-form">
        {verified && <AccountDetails account={account} />}
        <Appearance data={appearance} save={setAppearance} />
        {verified && (
          <>
            <button type="button" className="control" onClick={() => setMode("export")}>
              Download Backup
            </button>
            <button type="button" className="control" onClick={() => setMode("import")}>
              Import Backup
            </button>
          </>
        )}
        <button
          type="button"
          className="primary"
          onClick={() => {
            saveAppearance(appearance);
            close();
          }}
        >
          Done
        </button>
      </div>
    </Modal>
  );
}

function creationReviews(
  {
    home,
    goal,
    project,
    blocked,
  }: {
    home: boolean;
    goal?: GoalDto;
    project?: ProjectDto;
    blocked: boolean;
  },
  open: (kind: Kind, title: string) => boolean
): CreationReview | undefined {
  if (blocked) return;
  const review = (kind: Kind) => (title: string) => open(kind, title);
  if (project) return project.archived ? undefined : { Task: review("Task") };
  if (goal) return { Project: review("Project") };
  if (home) return { Goal: review("Goal"), Project: review("Project") };
}

function Page({
  assistant,
  account,
  lease,
  signOut,
  logoutFailed,
  recheck,
  recheckStream,
  connection,
  getConnection,
  changes,
  projectId,
  viewId,
  goalId,
  taskId,
  home,
  comparing,
  appearance,
  setAppearance,
}: Props & {
  assistant: ReturnType<typeof browserAssistant>;
  projectId?: string;
  viewId?: string;
  goalId?: string;
  taskId?: string;
  home: boolean;
  comparing: boolean;
  changes: ReturnType<typeof usePlanningChanges>;
  appearance: AppearanceSettings;
  setAppearance: (settings: AppearanceSettings) => void;
}) {
  const navigate = useNavigate();
  const [search, setSearch] = useSearchParams();
  const goalIds = search.get("goalIds");
  const projectIds = search.get("projectIds");
  const mode = search.get("mode");
  const comparison = useMemo<ComparisonScope | undefined>(
    () =>
      comparing
        ? {
            mode: mode === "projects" ? "projects" : "tasks",
            selection: readTaskSelection(goalIds, projectIds),
          }
        : undefined,
    [comparing, goalIds, projectIds, mode]
  );
  const override = viewId ? search.get("filter")?.trim() : undefined;
  const slice = viewId ? tableSliceFilter(search.get("slice")) : undefined;
  const [editing, setEditing] = useState<TaskEdit>();
  const [dialog, setDialog] = useState<"settings" | "help" | "picker" | "search">();
  const [create, setCreate] = useState<{
    kind: Kind;
    initialTitle?: string;
    taskGroup?: TaskGroup;
  }>();
  const [editingView, setEditingView] = useState<"new" | "fields" | ViewDto>();
  const recheckAccount = useCallback(() => {
    setEditing(undefined);
    setCreate(undefined);
    setEditingView(undefined);
    recheck();
  }, [recheck]);
  const {
    data,
    currentData,
    filter,
    savedFilter,
    status,
    canWrite,
    reconnecting,
    disabled,
    refresh,
    expire,
    changeTask,
    changeTasks,
    changeFieldValue,
    changeRoadmapDates,
    moveTask,
    moveColumn,
    saveLimits,
    saveWidths,
    wip,
  } = usePlanning(
    projectId,
    viewId,
    override,
    slice,
    recheckAccount,
    comparison,
    [editing, create, editingView].some(Boolean),
    { owner: account.id, connection, getConnection, changes }
  );
  const availability = planningAvailability(connection.phase, reconnecting, recheckStream, refresh);
  const writeAccess = { availability, canWrite };
  const { goals = [], projects = [], project, views = [] } = data ?? {};
  useEffect(() => {
    if (status === "ready" && editingView === "fields" && !project) setEditingView(undefined);
  }, [status, editingView, project]);
  const goal = goals.find((item) => item.id === (goalId ?? project?.goalId));
  const activeView = views.find((view) => view.id === viewId);
  const title = taskId
    ? "Task"
    : comparing
      ? "Compare work"
      : (project?.title ?? goal?.title ?? "Home");
  const searchAvailable = connection.phase === "verified";
  useShortcuts(setDialog, searchAvailable);
  const menu = {
    name: account.displayName,
    settings: () => setDialog("settings"),
    help: () => setDialog("help"),
    signOut,
  };
  const close = () => setDialog(undefined);
  const { recent, loaded } = useHome(lease, data);
  const tree = { goals, projects, goal, project, comparing, ...recent };

  function applyFilter(query: string) {
    const next = new URLSearchParams(search);
    if (query || savedFilter) next.set("filter", query);
    else next.delete("filter");
    setSearch(next);
  }

  function filterReview() {
    if (!viewId || connection.phase !== "verified" || !activeView) return;
    return {
      viewId,
      apply(id: string, query: string) {
        if (id !== viewId || getConnection().phase !== "verified") return false;
        applyFilter(query);
        return true;
      },
    };
  }

  function restoreFilter() {
    if (!search.has("filter")) {
      void refresh();
      return;
    }
    const next = new URLSearchParams(search);
    next.delete("filter");
    setSearch(next, { replace: true });
  }

  function add(kind: Kind) {
    return (
      <button
        type="button"
        className="primary"
        disabled={disabled}
        onClick={() => setCreate({ kind })}
      >
        <Plus size={16} />
        New {kind}
      </button>
    );
  }

  function reviewCreation(kind: Kind, title: string) {
    if (!canWrite()) return false;
    setCreate({ kind, initialTitle: title });
    return true;
  }

  function content() {
    if (comparison) {
      const activeComparison = data?.comparison === comparison ? data : undefined;
      return (
        <Comparison
          goals={goals}
          projects={projects}
          scope={comparison}
          tasks={activeComparison?.tasks}
          selectedProjects={activeComparison?.selectedProjects}
          owner={account.id}
          disabled={disabled}
          canWrite={canWrite}
          expire={expire}
          search={search}
          setSearch={setSearch}
        />
      );
    }
    if ((projectId && !project) || (goalId && !goal))
      return (
        <p className="empty">
          This item could not be found
          <Link to="/" className="text-button">
            Go Home
          </Link>
        </p>
      );
    if (project)
      return (
        <ProjectViews
          owner={account.id}
          project={project}
          tasks={currentData?.tasks}
          board={currentData?.board}
          wip={wip}
          saveLimits={saveLimits}
          saveWidths={saveWidths}
          roadmapTasks={currentData?.roadmapTasks}
          roadmapDependencies={currentData?.roadmapDependencies}
          views={views}
          viewId={viewId}
          filter={filter}
          override={currentData?.taskOverride}
          filterError={currentData?.filterError}
          applyFilter={applyFilter}
          restoreFilter={restoreFilter}
          saving={status === "saving"}
          addTask={(taskGroup) => {
            if (!create && !disabled && !project.archived && canWrite())
              setCreate({ kind: "Task", taskGroup });
          }}
          edit={setEditing}
          editingView={editingView}
          editView={setEditingView}
          changeTask={changeTask}
          changeTasks={changeTasks}
          changeFieldValue={changeFieldValue}
          changeRoadmapDates={changeRoadmapDates}
          moveTask={moveTask}
          moveColumn={moveColumn}
          disabled={disabled}
          writeAccess={writeAccess}
          refresh={refresh}
          expire={expire}
        />
      );
    return (
      <>
        {!goal && (
          <section>
            <header className="section-heading">
              <h2>Goals</h2>
              {add("Goal")}
            </header>
            <Goals {...tree} />
          </section>
        )}
        {home && data && (
          <OpenTasks
            owner={account.id}
            projects={projects}
            disabled={disabled}
            expire={expire}
            edit={setEditing}
          />
        )}
        <section>
          <header className="section-heading">
            <h2>Projects</h2>
            {add("Project")}
          </header>
          <Projects {...tree} />
        </section>
        {home && (
          <SharedProjectList
            key={account.id}
            owner={account.id}
            ready={connection.phase === "verified"}
            expire={expire}
          />
        )}
      </>
    );
  }

  return (
    <div className="workspace planning">
      <PageTitle page={title} />
      <button
        type="button"
        className="skip-link"
        onClick={() => document.getElementById("workspace-content")?.focus()}
      >
        Skip to Content
      </button>
      <aside className="sidebar">
        <Link to="/" className="wordmark">
          <img alt="" src={logo} />
          Milestones
        </Link>
        <Tree {...tree} />
        <AccountMenu {...menu} />
      </aside>
      <main id="workspace-content" className="content" tabIndex={-1}>
        <div className="mobile-header">
          <button
            type="button"
            className="icon-button"
            aria-label="Open goals and projects"
            onClick={() => setDialog("picker")}
          >
            <Layers size={18} />
          </button>
          <AccountMenu {...menu} />
        </div>
        <header className="page-header">
          <div>
            {project && goal && (
              <p className="eyebrow">
                <Link to={goalUrl(goal.id)}>{goal.title}</Link>
              </p>
            )}
            <h1>{title}</h1>
            {project?.archived && <span className="status">Archived</span>}
          </div>
          <div className="header-actions">
            <PlanningSearch
              owner={account.id}
              getConnection={getConnection}
              available={searchAvailable}
              open={dialog === "search"}
              activate={() => setDialog("search")}
              openTask={(initial) => setEditing({ initial })}
              expire={expire}
              close={close}
            />
            <PlanningRefresh status={status} refresh={refresh} availability={availability} />
            <Assistant
              key={account.id}
              access={assistant}
              reviewCreation={creationReviews(
                {
                  home,
                  goal,
                  project,
                  blocked: [disabled, create, editing].some(Boolean),
                },
                reviewCreation
              )}
              reviewFilter={filterReview()}
              enabled={connection.phase === "verified"}
              project={project}
              goal={goal}
              view={activeView}
            />
            <ProjectShareAction
              project={project}
              owner={account.id}
              access={writeAccess}
              disabled={disabled}
              expire={expire}
            />
            {project && !project.archived && add("Task")}
          </div>
        </header>
        {logoutFailed && <p role="alert">{messages.logoutFailed}</p>}
        <PlanningStatus
          status={status}
          loaded={loaded}
          cached={Boolean(recent)}
          refresh={refresh}
          availability={availability}
        />
        {taskId ? (
          <TaskPermalink
            taskId={taskId}
            owner={account.id}
            connection={connection}
            getConnection={getConnection}
            open={setEditing}
            expire={expire}
          />
        ) : (
          loaded && content()
        )}
      </main>
      {dialog === "picker" && (
        <Modal title="Goals and Projects" variant="palette" close={close}>
          <Tree {...tree} close={close} />
        </Modal>
      )}
      {dialog === "help" && (
        <Shortcuts
          entries={[
            ["Search", "Ctrl / ⌘ K"],
            ["Home", "H"],
            ["Keyboard Shortcuts", "Shift ?"],
            ["Move a Table Row", "↑ / ↓ on the grip"],
            ["Move or Resize a Roadmap Bar", "← / → (Shift for 7 days)"],
          ]}
          close={close}
        />
      )}
      {dialog === "settings" && (
        <Settings
          account={account}
          appearance={appearance}
          setAppearance={setAppearance}
          backup={{
            projects,
            connection,
            getConnection,
            refresh,
            expire: () => {
              close();
              expire();
            },
          }}
          close={close}
        />
      )}
      {editing && (
        <TaskEditor
          {...editing}
          assistant={assistant}
          home={home}
          owner={account.id}
          project={projects.find((item) => item.id === (projectId ?? editing.initial.projectId))}
          writeAccess={writeAccess}
          close={() => {
            if (taskId) navigate(planningProjectUrl(editing.initial.projectId));
            else setEditing(undefined);
          }}
          refresh={refresh}
          expire={expire}
        />
      )}
      {create && (
        <Create
          {...create}
          writeAccess={writeAccess}
          goals={goals}
          goal={goal}
          project={project}
          close={() => setCreate(undefined)}
          expire={expire}
          saved={(path) => {
            setCreate(undefined);
            if (path) navigate(path);
            else refresh();
          }}
          refresh={() => {
            setCreate(undefined);
            refresh();
          }}
        />
      )}
    </div>
  );
}

function planningShortcut(event: KeyboardEvent) {
  if (event.altKey || document.querySelector("dialog[open]")) return;
  const key = event.key.toLowerCase();
  if (event.ctrlKey || event.metaKey) return key === "k" && !event.shiftKey ? "search" : undefined;
  if (
    event.target instanceof HTMLElement &&
    event.target.closest("input, textarea, select, [contenteditable]")
  )
    return;
  if (key === "?") return "help";
  if (key === "h") return "home";
}

function useShortcuts(setDialog: (dialog: "help" | "search") => void, searchAvailable: boolean) {
  const navigate = useNavigate();
  useLayoutEffect(() => {
    function shortcut(event: KeyboardEvent) {
      switch (planningShortcut(event)) {
        case "search":
          if (!searchAvailable) return;
          event.preventDefault();
          setDialog("search");
          break;
        case "help":
          setDialog("help");
          break;
        case "home":
          navigate("/");
      }
    }
    window.addEventListener("keydown", shortcut);
    return () => window.removeEventListener("keydown", shortcut);
  }, [setDialog, navigate, searchAvailable]);
}

function PlanningRefresh({
  status,
  refresh,
  availability,
}: {
  status: ReturnType<typeof usePlanning>["status"];
  refresh: () => void;
  availability?: PlanningAvailability;
}) {
  return (
    <button
      type="button"
      className="icon-button"
      aria-label="Refresh"
      onClick={refresh}
      disabled={Boolean(availability) || ["loading", "saving"].includes(status)}
    >
      <RefreshCw size={16} />
    </button>
  );
}

function PlanningStatus({
  status,
  loaded,
  cached,
  refresh,
  availability,
}: {
  status: ReturnType<typeof usePlanning>["status"];
  loaded: boolean;
  cached: boolean;
  refresh: () => void;
  availability?: PlanningAvailability;
}) {
  if (availability) return <ConnectionStatus availability={availability} />;
  if (status === "ready") return null;
  if (status === "failed")
    return (
      <div role="alert" className="empty">
        {loaded
          ? "Couldn’t refresh. These items may be out of date."
          : "Couldn’t load your workspace."}
        <button type="button" className="control" onClick={refresh}>
          {messages.retry}
        </button>
      </div>
    );
  return (
    <p role="status" className={loaded && !cached ? "sr-only" : undefined}>
      {cached ? "Showing recent items. Refreshing…" : status === "saving" ? "Saving…" : "Loading…"}
    </p>
  );
}
