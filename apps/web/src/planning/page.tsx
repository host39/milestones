import type { GoalDto, ProjectDto, TaskDto, ViewDto } from "@milestones/contracts";
import { ApiError } from "@web/api/errors";
import {
  getTask,
  listOpenTasks,
  OwnerMismatch,
  patchProject,
  patchTask,
  searchPlanning,
  taskSelectionLimit,
} from "@web/api/planning";
import { canEdit } from "@web/api/sharing";
import { browserAssistant } from "@web/assistant/api";
import { AssistantPanel, type CreationReview, useProvider } from "@web/assistant/panel";
import { messages } from "@web/auth/messages";
import { PageTitle } from "@web/components/Layout/PageTitle";
import { EncryptionNotices } from "@web/encryption/people";
import { readAppearance, useAppearance } from "@web/planning/appearance";
import { usePlanningChanges } from "@web/planning/changes";
import { Comparison, readTaskSelection, selectionTitle } from "@web/planning/comparison";
import {
  ConnectionStatus,
  type PlanningAvailability,
  planningAvailability,
} from "@web/planning/connection";
import { Create, type Kind, type TaskGroup } from "@web/planning/create";
import {
  type ComparisonScope,
  type PlanningConnection,
  roleIn,
  unauthorized,
  usePlanning,
} from "@web/planning/data";
import { type ProgressMap, searchContext, treeItems, useProgress } from "@web/planning/directory";
import { GoalHeader, GoalProjects } from "@web/planning/goal-page";
import { HabitsProvider } from "@web/planning/habits-session";
import { Home } from "@web/planning/home";
import { type HomeDirectory, type HomeLease, readHome, saveHome } from "@web/planning/home-cache";
import { Inbox, useInboxCount } from "@web/planning/inbox";
import { Invitations } from "@web/planning/invitations";
import { type EditedItem, ItemEditor } from "@web/planning/item-editor";
import { Goals } from "@web/planning/lists";
import type { OpenTaskAccess } from "@web/planning/open-tasks";
import { WorkloadLink } from "@web/planning/people";
import { ProjectHeader } from "@web/planning/project-header";
import type { ProjectMove } from "@web/planning/project-overview";
import { ProjectViews } from "@web/planning/project-views";
import { PlanningSearch } from "@web/planning/search";
import { type Account, Settings } from "@web/planning/settings";
import { ShareAction } from "@web/planning/share";
import { LatestUpdates, UpdatesAction, useLatestUpdates } from "@web/planning/status-updates";
import { tableSliceFilter } from "@web/planning/table-slice";
import { type TaskEdit, TaskEditor } from "@web/planning/task-editor";
import { TaskPermalink } from "@web/planning/task-permalink";
import { planningProjectUrl } from "@web/planning/view-path";
import { type AppearanceSettings, NewMenu, Shortcuts } from "@web/workspace/dialogs";
import { NewButton } from "@web/workspace/home";
import {
  AccountMenu,
  GoalPicker,
  goalUrl,
  InboxButton,
  MobileNav,
  type Selection,
  Sidebar,
} from "@web/workspace/navigation";
import { ArrowLeft, Pencil, Plus, RefreshCw } from "lucide-react";
import { useCallback, useEffect, useEffectEvent, useLayoutEffect, useMemo, useState } from "react";
import { Link, useLocation, useMatch, useNavigate, useSearchParams } from "react-router-dom";

type Dialog = "inbox" | "settings" | "help" | "picker" | "search" | "assistant" | "new";

type Props = {
  account: Account;
  encrypted: boolean;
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
  // The page remounts on every address, so what its sidebar shows lives here.
  const [directory, setDirectory] = useState<HomeDirectory>();
  const [expansion, setExpansion] = useState<Record<string, boolean>>({});
  const progress = useProgress(props.account.id, directory?.projects);
  const updates = useLatestUpdates(props.account.id, directory);
  const inbox = useInboxCount(props.account.id, directory);
  return (
    <HabitsProvider>
      <LatestUpdates value={updates}>
        <Page
          key={pathname}
          {...props}
          directory={directory}
          setDirectory={setDirectory}
          progress={progress}
          inbox={inbox}
          expansion={expansion}
          expand={(id, open) => setExpansion({ ...expansion, [id]: open })}
          assistant={assistant}
          lease={pathname === "/" ? props.lease : undefined}
          changes={changes}
          projectId={projectId}
          viewId={viewRoute?.viewId}
          goalId={goalId}
          taskId={taskId}
          home={pathname === "/"}
          allGoals={pathname === "/goals"}
          comparing={pathname === "/selection"}
          appearance={appearance}
          setAppearance={setAppearance}
        />
      </LatestUpdates>
    </HabitsProvider>
  );
}

// A cached directory can fill the lists, never the editable planning model.
function useHome(lease: HomeLease | undefined, data: ReturnType<typeof usePlanning>["data"]) {
  const [recent, setRecent] = useState<{ lease: HomeLease; directory: HomeDirectory }>();
  useEffect(() => {
    if (!lease) return;
    if (data) {
      if (data.sharedStatus === "loading") return;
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
  encrypted,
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
  allGoals,
  comparing,
  appearance,
  setAppearance,
  directory,
  setDirectory,
  progress,
  inbox,
  expansion,
  expand,
}: Props & {
  assistant: ReturnType<typeof browserAssistant>;
  projectId?: string;
  viewId?: string;
  goalId?: string;
  taskId?: string;
  home: boolean;
  allGoals: boolean;
  comparing: boolean;
  directory?: HomeDirectory;
  setDirectory: (directory?: HomeDirectory) => void;
  progress?: ProgressMap;
  inbox: ReturnType<typeof useInboxCount>;
  expansion: Readonly<Record<string, boolean>>;
  expand: (id: string, open: boolean) => void;
  changes: ReturnType<typeof usePlanningChanges>;
  appearance: AppearanceSettings;
  setAppearance: (settings: AppearanceSettings) => void;
}) {
  const navigate = useNavigate();
  const [search, setSearch] = useSearchParams();
  const goalIds = search.get("goalIds");
  const projectIds = search.get("projectIds");
  const mode = search.get("mode");
  const comparison = useMemo<ComparisonScope | undefined>(() => {
    if (!comparing) return;
    const selection = readTaskSelection(goalIds, projectIds);
    const tasks = mode === "tasks" || selection.projectIds.length > 0;
    return { mode: tasks ? "tasks" : "projects", selection };
  }, [comparing, goalIds, projectIds, mode]);
  const override = viewId ? search.get("filter")?.trim() : undefined;
  const slice = viewId ? tableSliceFilter(search.get("slice")) : undefined;
  const [editing, setEditing] = useState<TaskEdit>();
  const [dialog, setDialog] = useState<Dialog>();
  const [prompt, setPrompt] = useState("");
  const [editingItem, setEditingItem] = useState<EditedItem>();
  const [notice, setNotice] = useState("");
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
    setEditingItem(undefined);
    setDirectory(undefined);
    recheck();
  }, [recheck, setDirectory]);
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
    saveOutsideProject,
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
    goalId,
    projectId,
    viewId,
    override,
    slice,
    recheckAccount,
    comparison,
    [editing, create, editingView, editingItem].some(Boolean),
    { owner: account.id, connection, getConnection, changes }
  );
  const loadOpenTasks = useCallback<OpenTaskAccess<TaskDto>["load"]>(
    (page, signal) => listOpenTasks(account.id, page, signal),
    [account.id]
  );
  const openTasksEnded = useCallback(
    (error: unknown) => {
      if (!unauthorized(error) && !(error instanceof OwnerMismatch)) return false;
      expire();
      return true;
    },
    [expire]
  );
  const availability = planningAvailability(connection.phase, reconnecting, recheckStream, refresh);
  const writeAccess = { availability, canWrite };
  const { goals = [], projects = [], project, views = [], shared, members } = data ?? {};
  const roleOf = (id: string) => roleIn(shared, id);
  const owned = <Item extends { id: string }>(items: Item[]) =>
    items.filter(({ id }) => roleOf(id) === "owner");
  useEffect(() => {
    if (status === "ready" && editingView === "fields" && !project) setEditingView(undefined);
  }, [status, editingView, project]);
  const goal = goals.find((item) => item.id === (goalId ?? project?.goalId));
  const activeView = views.find((view) => view.id === viewId);
  const role = roleOf((project ?? goal)?.id ?? "");
  const addsTasks = canEdit(role) && !project?.archived;
  const compared = comparison && [
    ...comparison.selection.goalIds,
    ...comparison.selection.projectIds,
  ];
  const only =
    compared?.length === 1
      ? [...goals, ...projects].find(({ id }) => id === compared[0])
      : undefined;
  const title = pageTitle({ taskId, comparison, allGoals, item: project ?? goal ?? only });
  const verified = connection.phase === "verified";
  const provider = useProvider(assistant, verified, dialog === "assistant");
  function newTask() {
    if (!create && addsTasks && canWrite()) setCreate({ kind: "Task" });
  }
  useShortcuts(setDialog, newTask, verified, Boolean(provider));
  useEffect(() => {
    if (data) setDirectory({ goals: data.goals, projects: data.projects });
  }, [data, setDirectory]);
  const menu = {
    name: account.displayName,
    settings: () => setDialog("settings"),
    help: () => setDialog("help"),
    signOut,
  };
  const close = () => setDialog(undefined);
  const openInbox =
    verified && inbox.count !== undefined
      ? { count: inbox.count, open: () => setDialog("inbox") }
      : undefined;
  const { recent, loaded } = useHome(lease, data);
  const known = data ?? directory ?? recent ?? { goals, projects };
  const tree = {
    ...treeItems(known, progress),
    goal: goalId ?? project?.goalId ?? undefined,
    project: projectId,
    selected: {
      goals: comparison?.selection.goalIds ?? [],
      projects: comparison?.selection.projectIds ?? [],
    },
    select,
    selectionLimit: taskSelectionLimit,
    expansion,
    expand,
    add: () => setCreate({ kind: "Goal" }),
    addDisabled: disabled,
  };
  const openSearch = verified ? () => setDialog("search") : undefined;

  function select({ goals, projects }: Selection) {
    if (!goals.length && !projects.length) return navigate("/");
    const next = new URLSearchParams(comparing ? search : undefined);
    next.delete("goalIds");
    next.delete("projectIds");
    if (goals.length) next.set("goalIds", goals.join(","));
    if (projects.length) next.set("projectIds", projects.join(","));
    navigate(`/selection?${next}`);
  }

  const moveProject: ProjectMove = async (item, status) => {
    setNotice("");
    const failure = await saveOutsideProject((signal) => patchProject(item, { status }, signal));
    if (failure) setNotice(`Couldn’t move ${item.title}. Refresh and try again.`);
  };

  async function finishTask(task: TaskDto) {
    const changes = { status: "done" } as const;
    const failure = await saveOutsideProject((signal) => patchTask(task, changes, signal));
    if (failure) setEditing({ initial: task, failure: { changes, error: failure.error } });
  }

  function askAssistant(text: string) {
    setPrompt(text);
    setDialog("assistant");
  }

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
          members={activeComparison?.members}
          selectedProjects={activeComparison?.selectedProjects}
          owner={account.id}
          disabled={disabled}
          canWrite={canWrite}
          expire={expire}
          progress={progress}
          shared={shared}
          move={moveProject}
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
          role={role}
          members={members}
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
            if (!create && !disabled && addsTasks && canWrite())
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
    if (goal)
      return (
        <GoalProjects
          goal={goal}
          projects={projects}
          progress={progress}
          shared={shared}
          move={moveProject}
          add={role === "owner" ? () => setCreate({ kind: "Project" }) : undefined}
          owner={account.id}
          disabled={disabled}
          canWrite={canWrite}
          expire={expire}
        />
      );
    if (allGoals) return <Goals goals={known.goals} projects={known.projects} />;
  }

  function actions() {
    const item = project ?? goal;
    return (
      <>
        <PlanningRefresh status={status} refresh={refresh} availability={availability} />
        {item && (
          <WorkloadLink
            key={item.id}
            item={{ kind: project ? "project" : "goal", id: item.id }}
            owner={account.id}
            refreshed={data}
            expire={expire}
          />
        )}
        {item && (
          <UpdatesAction
            item={{ kind: project ? "project" : "goal", id: item.id, title: item.title }}
            role={role}
            owner={account.id}
            access={writeAccess}
            disabled={disabled}
            expire={expire}
            changed={() => void refresh()}
          />
        )}
        {item && (
          <ShareAction
            item={{ kind: project ? "project" : "goal", id: item.id, title: item.title }}
            parentGoal={project ? goal : undefined}
            role={role}
            owner={account.id}
            access={writeAccess}
            disabled={disabled}
            expire={expire}
            changed={() => void refresh()}
            left={() => navigate("/")}
          />
        )}
      </>
    );
  }

  function editButton(item: EditedItem) {
    return (
      <button
        type="button"
        className="icon-button"
        aria-label={`Edit ${item.kind}`}
        title={`Edit ${item.kind}`}
        disabled={disabled}
        onClick={() => setEditingItem(item)}
      >
        <Pencil size={15} aria-hidden />
      </button>
    );
  }

  function header() {
    if (project)
      return (
        <ProjectHeader
          project={project}
          goal={goal}
          progress={progress}
          sharedBy={shared?.get(project.id)?.owner}
        >
          {actions()}
          {role === "owner" && editButton({ kind: "Project", item: project })}
          {addsTasks && add("Task")}
        </ProjectHeader>
      );
    if (goal)
      return (
        <GoalHeader goal={goal} projects={projects} sharedBy={shared?.get(goal.id)?.owner}>
          {actions()}
          {role === "owner" && editButton({ kind: "Goal", item: goal })}
          {role === "owner" && add("Project")}
        </GoalHeader>
      );
    return (
      <header className="page-header project-header">
        <h1>{title}</h1>
        <div className="header-actions">
          {actions()}
          {allGoals && add("Goal")}
        </div>
      </header>
    );
  }

  const planningStatus = (
    <>
      {logoutFailed && <p role="alert">{messages.logoutFailed}</p>}
      {notice && <p role="alert">{notice}</p>}
      <EncryptionNotices refreshed={data} changed={() => void refresh()} />
      {data?.sharedStatus === "loading" && <p role="status">Loading shared goals and projects…</p>}
      {data?.sharedStatus === "unavailable" && (
        <div role="status">
          Couldn’t load shared goals and projects.{" "}
          <button
            type="button"
            className="control"
            disabled={disabled}
            onClick={() => void refresh()}
          >
            Retry Shared Items
          </button>
        </div>
      )}
      {data && data.omitted > 0 && (
        <div role="status">
          Couldn’t display {data.omitted} {data.omitted === 1 ? "item" : "items"} in your workspace.
          {data.hidden.map((item) => (
            <div key={item.id}>
              Shared {item.kind} from <bdi>{item.owner}</bdi> ({item.id})
              <ShareAction
                item={{ kind: item.kind, id: item.id, title: item.id }}
                role={item.role}
                owner={account.id}
                access={writeAccess}
                disabled={disabled}
                expire={expire}
                changed={() => void refresh()}
                left={() => void refresh()}
              />
            </div>
          ))}
        </div>
      )}
      <PlanningStatus
        status={status}
        loaded={loaded}
        cached={Boolean(recent)}
        refresh={refresh}
        availability={availability}
      />
    </>
  );

  function main() {
    if (home)
      return (
        <Home
          goals={known.goals}
          projects={known.projects}
          progress={progress}
          shared={shared}
          live={data?.projects}
          loaded={loaded}
          load={loadOpenTasks}
          ended={openTasksEnded}
          readOnly={(id) => !canEdit(roleOf(id))}
          disabled={disabled}
          actions={actions()}
          status={planningStatus}
          add={
            <NewButton
              add={() => setDialog(dialog === "new" ? undefined : "new")}
              disabled={disabled}
            />
          }
          edit={setEditing}
          finish={(task) => void finishTask(task)}
          invitations={
            verified && (
              <Invitations
                owner={account.id}
                refreshed={data}
                joined={() => void refresh()}
                expire={expire}
              />
            )
          }
        />
      );
    return (
      <>
        {header()}
        {planningStatus}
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
      </>
    );
  }

  return (
    <div className="workspace planning">
      <PageTitle page={encrypted ? undefined : title} />
      <button
        type="button"
        className="skip-link"
        onClick={() => document.getElementById("workspace-content")?.focus()}
      >
        Skip to Content
      </button>
      <Sidebar
        {...tree}
        home={home}
        search={openSearch}
        inbox={openInbox}
        account={<AccountMenu {...menu} />}
      />
      <main id="workspace-content" className="content" tabIndex={-1}>
        <div className="mobile-header">
          {!home && (
            <Link
              className="icon-button"
              aria-label="Back"
              to={project?.goalId ? goalUrl(project.goalId) : "/"}
            >
              <ArrowLeft size={18} aria-hidden />
            </Link>
          )}
          <strong>{title}</strong>
          {openInbox && <InboxButton {...openInbox} />}
          <AccountMenu {...menu} />
        </div>
        {main()}
        {dialog === "new" && (
          <NewMenu
            kinds={["Task", "Project", "Goal"]}
            add={(kind) => {
              close();
              setCreate({ kind });
            }}
          />
        )}
      </main>
      <MobileNav home={home} goals={() => setDialog("picker")} search={openSearch} />
      {dialog === "inbox" && (
        <Inbox
          owner={account.id}
          joined={() => void refresh()}
          expire={expire}
          close={() => {
            close();
            inbox.recount();
          }}
        />
      )}
      {dialog === "picker" && <GoalPicker {...tree} close={close} />}
      {dialog === "search" && verified && (
        <PlanningSearch
          find={(term, page, signal) => searchPlanning(term, page, account.id, signal)}
          loadTask={({ id, projectId }, signal) =>
            getTask({ id, projectId, parentTaskId: null }, signal, account.id)
          }
          openTask={(initial) => setEditing({ initial })}
          session={() => {
            const current = getConnection();
            return current.phase === "verified" ? current : undefined;
          }}
          failure={searchFailure}
          context={searchContext(known, progress)}
          ask={provider ? askAssistant : undefined}
          expire={expire}
          close={close}
        />
      )}
      {dialog === "assistant" && provider && (
        <AssistantPanel
          key={account.id}
          provider={provider}
          access={assistant}
          initialPrompt={prompt}
          reviewCreation={creationReviews(
            {
              home: home || allGoals,
              goal: role === "owner" ? goal : undefined,
              project: role === "owner" ? project : undefined,
              blocked: [disabled, create, editing, editingItem].some(Boolean),
            },
            reviewCreation
          )}
          reviewFilter={filterReview()}
          project={role === "owner" ? project : undefined}
          goal={role === "owner" ? goal : undefined}
          view={role === "owner" ? activeView : undefined}
          close={close}
        />
      )}
      {dialog === "help" && (
        <Shortcuts
          entries={[
            ["Search", "Ctrl / ⌘ K"],
            ...(provider ? [["Ask AI", "Ctrl / ⌘ J"]] : []),
            ["New Task", "N"],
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
            projects: owned(projects),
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
          role={roleOf(editing.initial.projectId)}
          writeAccess={writeAccess}
          close={() => {
            if (taskId) navigate(planningProjectUrl(editing.initial.projectId));
            else setEditing(undefined);
          }}
          refresh={refresh}
          expire={expire}
        />
      )}
      {editingItem && (
        <ItemEditor
          key={editingItem.item.id}
          {...editingItem}
          goals={owned(goals)}
          owner={account.id}
          writeAccess={writeAccess}
          close={() => setEditingItem(undefined)}
          expire={expire}
          saved={(path) => {
            setEditingItem(undefined);
            if (path) navigate(path);
            else void refresh();
          }}
        />
      )}
      {create && (
        <Create
          {...create}
          writeAccess={writeAccess}
          goals={owned(goals)}
          goal={goal}
          projects={projects.filter(({ id }) => canEdit(roleOf(id)))}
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

function pageTitle({
  taskId,
  comparison,
  allGoals,
  item,
}: {
  taskId?: string;
  comparison?: ComparisonScope;
  allGoals: boolean;
  item?: { title: string };
}) {
  if (taskId) return "Task";
  if (comparison) return item?.title ?? selectionTitle(comparison.selection);
  if (allGoals) return "Goals";
  return item?.title ?? "Home";
}

function searchFailure(error: unknown) {
  const status = error instanceof ApiError ? error.status : 0;
  if (unauthorized(error) || status === 412) return "ended";
  if (status === 400) return "query";
}

const commandKeys: Record<string, "search" | "assistant"> = { k: "search", j: "assistant" };
const pageKeys: Record<string, "help" | "home" | "task"> = { "?": "help", h: "home", n: "task" };

function planningShortcut(event: KeyboardEvent) {
  if (event.altKey || document.querySelector("dialog[open]")) return;
  const key = event.key.toLowerCase();
  if (event.ctrlKey || event.metaKey) return event.shiftKey ? undefined : commandKeys[key];
  if (
    event.target instanceof HTMLElement &&
    event.target.closest("input, textarea, select, [contenteditable]")
  )
    return;
  return pageKeys[key];
}

function useShortcuts(
  setDialog: (dialog: Dialog) => void,
  newTask: () => void,
  searchAvailable: boolean,
  assistantAvailable: boolean
) {
  const navigate = useNavigate();
  const run = useEffectEvent((event: KeyboardEvent) => {
    const action = planningShortcut(event);
    switch (action) {
      case "search":
      case "assistant":
        if (!(action === "search" ? searchAvailable : assistantAvailable)) return;
        event.preventDefault();
        setDialog(action);
        break;
      case "help":
        setDialog("help");
        break;
      case "task":
        event.preventDefault();
        newTask();
        break;
      case "home":
        navigate("/");
    }
  });
  useLayoutEffect(() => {
    const shortcut = (event: KeyboardEvent) => run(event);
    window.addEventListener("keydown", shortcut);
    return () => window.removeEventListener("keydown", shortcut);
  }, []);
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
