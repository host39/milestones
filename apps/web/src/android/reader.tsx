import { ReaderShell } from "@web/android/account";
import {
  type Account,
  androidKeys,
  type Creation,
  type Directory,
  type Editable,
  type EditTarget,
  readOpenTasks,
  synchronize,
} from "@web/android/api";
import { StatusBoard, useBoardMove } from "@web/android/board";
import { DetailsEditor } from "@web/android/details";
import { AddButton, QuickAdd, useQuickAdd } from "@web/android/quick-add";
import { type Page, type ProjectViews, useReaderPage } from "@web/android/reader-page";
import { ProjectRoadmap, RoadmapEditor, useRoadmapDates } from "@web/android/roadmap";
import { layoutUrl, type Selection, useSelection } from "@web/android/selection";
import { ProjectTable, TableInsights } from "@web/android/table";
import {
  Pagination,
  PlannedTasks,
  TaskGroups,
  type TaskTarget,
  useTaskStatus,
} from "@web/android/tasks";
import { taskSelectionLimit } from "@web/api/planning";
import type { CreationReview } from "@web/assistant/panel";
import { EncryptionNotices } from "@web/encryption/people";
import { selectionTitle } from "@web/planning/comparison";
import { ConnectionStatus } from "@web/planning/connection";
import { type ProgressMap, searchContext, treeItems } from "@web/planning/directory";
import { GoalHeader } from "@web/planning/goal-page";
import { Home } from "@web/planning/home";
import { type GoalItem, Goals, ProjectCard, type ProjectItem } from "@web/planning/lists";
import { ProjectHeader } from "@web/planning/project-header";
import { viewLayouts } from "@web/planning/view-layout";
import { planningProjectUrl } from "@web/planning/view-path";
import { goalUrl, type Selection as Ticked } from "@web/workspace/navigation";
import { ListChecks, Pencil, RefreshCw } from "lucide-react";
import {
  type Dispatch,
  type ReactElement,
  type SetStateAction,
  useCallback,
  useEffect,
  useMemo,
  useState,
} from "react";
import { flushSync } from "react-dom";
import { Link, useNavigate } from "react-router-dom";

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

function edited(selection: Selection, target: EditTarget, latest?: Editable): Selection {
  const next = { ...selection, notice: undefined };
  if (!latest || target.kind !== "Task" || !target.tableRevision || selection.layout !== "table")
    return next;
  return { ...next, revision: target.tableRevision, taskCheck: latest };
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
  const { saving, setStatus } = useTaskStatus(account, recheck, (target, result) => {
    select((current) => {
      if (current !== selection) return current;
      return typeof result === "string"
        ? { ...current, notice: result }
        : edited(current, target, result);
    });
  });
  return { moving: boardMove || dates.saving || saving, move, dates, setStatus };
}

function ProjectTabs({
  project,
  views,
  current,
}: {
  project: string;
  views?: ProjectViews;
  current?: string;
}) {
  if (views === "failed") return <p role="alert">Couldn’t load the saved views. Try refreshing.</p>;
  return (
    <>
      <nav aria-label="Project Views" className="view-tabs">
        <Link to={planningProjectUrl(project)} aria-current={current ? undefined : "page"}>
          <ListChecks size={14} aria-hidden /> Tasks
        </Link>
        {views?.items.map(({ id, title, layout }) => {
          const Icon = viewLayouts[layout].icon;
          return (
            <Link
              key={id}
              to={layoutUrl(project, layout, id)}
              aria-current={id === current ? "page" : undefined}
            >
              <Icon size={14} aria-hidden /> {title}
            </Link>
          );
        })}
      </nav>
      {Boolean(views?.hidden) && (
        <p className="hint">
          {views?.hidden === 1
            ? "One more view opens only on the web."
            : `${views?.hidden} more views open only on the web.`}
        </p>
      )}
    </>
  );
}

function PageStatus({
  page,
  unavailable,
  large,
  covered,
  online,
}: {
  page?: Page | null;
  unavailable: boolean;
  large?: boolean;
  /** Whether an earlier answer still fills the page. */
  covered: boolean;
  online: boolean;
}) {
  return (
    <>
      {unavailable && (
        <p role="status">Live updates unavailable. Use Refresh to check for changes.</p>
      )}
      {page === undefined && !covered && (
        <p role="status">{online ? "Loading…" : "Reconnect to load this page."}</p>
      )}
      {page === null && (
        <p role="alert">
          {large
            ? "This view has more than 100 tasks. Use Tasks, or open it on the web."
            : "Couldn’t load this page. Try refreshing."}
        </p>
      )}
    </>
  );
}

function ProjectCards({
  projects,
  goals,
  progress,
}: {
  projects: ProjectItem[];
  goals?: GoalItem[];
  progress?: ProgressMap;
}) {
  if (!projects.length) return <p className="empty">No projects yet</p>;
  return (
    <div className="project-list">
      {projects.map((project) => (
        <ProjectCard
          key={project.id}
          project={project}
          goal={goals?.find(({ id }) => id === project.goalId)}
          progress={progress}
          showStatus
        />
      ))}
    </div>
  );
}

function pageTitle({ home, goals, picked }: Selection, item?: { title: string }) {
  if (home) return "Home";
  if (goals) return "Goals";
  return picked ? selectionTitle(picked) : (item?.title ?? "Loading…");
}

function backUrl({ home, goal, project }: Selection, projectGoal?: string | null) {
  if (home) return;
  if (goal) return "/goals";
  return project && projectGoal ? goalUrl(projectGoal) : "/";
}

function editTarget({ goal, project }: Selection): Exclude<EditTarget, TaskTarget> | undefined {
  if (project) return { kind: "Project", id: project };
  if (goal) return { kind: "Goal", id: goal };
}

function PageHeader({
  title,
  project,
  goal,
  directory,
}: {
  title: string;
  project?: ProjectItem;
  goal?: GoalItem;
  directory?: Directory;
}) {
  if (project)
    return <ProjectHeader project={project} goal={goal} progress={directory?.progress} />;
  if (goal) return <GoalHeader goal={goal} projects={directory?.projects ?? []} />;
  return (
    <header className="page-header project-header">
      <h1>{title}</h1>
    </header>
  );
}

function PageActions({
  target,
  edit,
  editable,
  refresh,
  refreshable,
}: {
  target?: EditTarget;
  edit: (target: EditTarget) => void;
  editable: boolean;
  refresh: () => void;
  refreshable: boolean;
}) {
  return (
    <>
      {target && (
        <button
          type="button"
          className="icon-button"
          aria-label={`Edit ${target.kind}`}
          disabled={!editable}
          onClick={() => edit(target)}
        >
          <Pencil size={17} aria-hidden />
        </button>
      )}
      <button
        type="button"
        className="icon-button"
        aria-label="Refresh"
        disabled={!refreshable}
        onClick={refresh}
      >
        <RefreshCw size={17} aria-hidden />
      </button>
    </>
  );
}

function DirectoryPage({
  selection,
  directory: { goals, projects, progress },
}: {
  selection: Selection;
  directory: Directory;
}) {
  if (selection.goals) return <AllGoals goals={goals} projects={projects} progress={progress} />;
  if (selection.goal && !goals.some(({ id }) => id === selection.goal))
    return <p className="empty">This goal could not be found</p>;
  const { goalIds, projectIds } = selection.picked ?? { goalIds: [selection.goal], projectIds: [] };
  if (!goalIds.length)
    return projectIds.length ? null : (
      <p className="empty">Tick goals or projects to see them together</p>
    );
  return (
    <ProjectCards
      projects={projects.filter(({ goalId }) => goalId && goalIds.includes(goalId))}
      goals={selection.picked && goals}
      progress={progress}
    />
  );
}

function AllGoals({ goals, projects, progress }: Directory) {
  const loose = projects.filter(({ goalId }) => goalId === null);
  return (
    <>
      <Goals goals={goals} projects={projects} />
      {loose.length > 0 && (
        <section aria-labelledby="no-goal">
          <h2 className="group-title" id="no-goal">
            No Goal
          </h2>
          <ProjectCards projects={loose} progress={progress} />
        </section>
      )}
    </>
  );
}

export function Reader({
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
  const navigate = useNavigate();
  const [selection, select] = useSelection();
  const [editing, edit] = useState<EditTarget>();
  const [expansion, setExpansion] = useState<Record<string, boolean>>({});
  const network = useNetwork(verify);
  const { online } = network;
  const { moving, move, dates, setStatus } = useViewActions(account, recheck, selection, select);
  const add = useQuickAdd(selection, refreshPage);
  const verified = !checking;
  const {
    page,
    shown,
    directory,
    views,
    connected,
    ready,
    unavailable,
    currentRoadmap,
    large,
    busy,
    sessionError,
  } = useReaderPage({
    moving,
    account,
    selection,
    select,
    verified,
    online,
    editing: Boolean(editing),
    drafting: Boolean(editing) || add.target?.kind === "Task",
    recheck,
    verify,
  });
  const keys = useMemo(() => androidKeys(account), [account]);
  const { goals = [], projects = [], progress } = directory ?? {};
  const project = projects.find(({ id }) => id === selection.project);
  const goal = goals.find(({ id }) => id === (selection.goal ?? project?.goalId));
  const item = selection.project ? project : goal;
  const title = pageTitle(selection, item);
  const savedView = shown && "view" in shown ? shown.view : undefined;
  const target = editTarget(selection);
  const loadOpenTasks = useCallback(
    ({ offset }: { offset: number }) => readOpenTasks(account, offset),
    [account]
  );

  function refreshPage() {
    if (online) select((current) => ({ ...current, notice: undefined }));
  }

  async function refresh() {
    try {
      await synchronize(account);
    } catch (error) {
      if (sessionError(error)) return;
    }
    refreshPage();
  }

  function go(offset: number) {
    select({ ...selection, offset, revision: savedView?.revision });
  }

  function tick({ goals, projects }: Ticked) {
    if (!goals.length && !projects.length) return navigate("/");
    const query = new URLSearchParams();
    if (goals.length) query.set("goalIds", goals.join(","));
    if (projects.length) query.set("projectIds", projects.join(","));
    navigate(`/selection?${query}`);
  }

  function created({ kind }: Creation, id: string) {
    if (kind !== "Task") navigate(kind === "Goal" ? goalUrl(id) : planningProjectUrl(id));
  }

  function creationReview(): CreationReview | undefined {
    if (!ready || editing || add.target || add.drafted) return;
    return Object.fromEntries(
      add.targets.map((next) => [
        next.kind,
        (title: string) => navigator.onLine && !document.hidden && add.reviewTitle(next, title),
      ])
    );
  }

  const taskProps = { busy, edit, setStatus };

  function listing() {
    switch (shown?.kind) {
      case "tasks":
        if (!shown.total) return <p className="empty">No tasks yet</p>;
        return <TaskGroups {...taskProps} {...shown} />;
      case "selection":
        if (!shown.total) return <p className="empty">No tasks in this selection</p>;
        return <PlannedTasks {...taskProps} items={shown.items} projects={projects} />;
      case "table":
        return <ProjectTable {...taskProps} table={shown} />;
      case "board":
        return (
          <StatusBoard
            board={shown}
            busy={busy}
            move={move}
            add={ready && !moving ? () => add.show(add.targets[0]) : undefined}
          />
        );
      case "roadmap":
        return <ProjectRoadmap roadmap={shown} busy={busy} editor={dates} />;
    }
  }

  const status = (
    <>
      {!online && <ConnectionStatus availability={{ status: "offline" }} />}
      {selection.notice && !moving && <p role="alert">{selection.notice}</p>}
      <PageStatus
        page={page}
        unavailable={unavailable}
        large={large}
        covered={selection.project || selection.picked ? Boolean(shown) : Boolean(directory)}
        online={online}
      />
    </>
  );

  return (
    <>
      <ReaderShell
        account={account}
        checking={checking}
        online={online}
        title={title}
        back={backUrl(selection, project?.goalId)}
        actions={
          <PageActions
            target={target}
            edit={edit}
            editable={connected && Boolean(page) && !moving}
            refresh={() => void refresh()}
            refreshable={connected && page !== undefined && !moving}
          />
        }
        tree={{
          ...treeItems({ goals, projects }, progress),
          goal: goal?.id,
          project: selection.project,
          selected: {
            goals: selection.picked?.goalIds ?? [],
            projects: selection.picked?.projectIds ?? [],
          },
          select: tick,
          selectionLimit: taskSelectionLimit,
          expansion,
          expand: (id, open) => setExpansion({ ...expansion, [id]: open }),
        }}
        search={{
          openTask: (hit) => edit({ kind: "Task", project: hit.projectId, initial: hit }),
          session: () => (connected && navigator.onLine ? account : undefined),
          context: searchContext({ goals, projects }, progress),
        }}
        project={selection.project ? project : undefined}
        goal={selection.goal ? goal : undefined}
        view={savedView}
        reviewCreation={creationReview()}
        refresh={refreshPage}
        recheck={recheck}
        signOut={signOut}
      >
        <EncryptionNotices keys={keys} refreshed={shown ?? directory} changed={refreshPage} />
        {selection.home ? (
          <Home
            goals={goals}
            projects={projects}
            progress={progress}
            live={projects}
            loaded={Boolean(directory)}
            load={loadOpenTasks}
            ended={sessionError}
            disabled={!connected || !page || moving}
            status={status}
            edit={({ initial }) => edit({ kind: "Task", project: initial.projectId, initial })}
            finish={(task) =>
              setStatus({ kind: "Task", project: task.projectId, initial: task }, "done")
            }
            add={<AddButton add={add} ready={ready} />}
          />
        ) : (
          <>
            <PageHeader title={title} project={project} goal={goal} directory={directory} />
            {selection.project && (
              <ProjectTabs project={selection.project} views={views} current={selection.view} />
            )}
            {status}
            {directory && !selection.project && (
              <DirectoryPage selection={selection} directory={directory} />
            )}
            {listing()}
            {shown && "items" in shown && shown.kind !== "board" && shown.kind !== "roadmap" && (
              <Pagination total={shown.total} offset={selection.offset} busy={busy} go={go} />
            )}
            {shown?.kind === "table" && (
              <TableInsights
                account={account}
                view={shown.view}
                ready={!busy}
                sessionError={sessionError}
              />
            )}
            <AddButton add={add} ready={ready} />
          </>
        )}
        <RoadmapEditor current={currentRoadmap} editor={dates} online={online} />
      </ReaderShell>
      {add.target && (
        <QuickAdd
          key={add.target.kind}
          {...add}
          target={add.target}
          account={account}
          verified={verified}
          online={online}
          ready={ready}
          retry={page === null ? refreshPage : undefined}
          recheck={verify}
          created={created}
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
