import { PageTitle } from "@web/components/Layout/PageTitle";
import { type Placement, placeCard } from "@web/workspace/board";
import {
  Create,
  DateSheet,
  type Kind,
  Palette,
  Preferences,
  Shortcuts,
} from "@web/workspace/dialogs";
import { GoalCards, Home } from "@web/workspace/home";
import {
  canMoveProject,
  colors,
  layouts,
  makeTask,
  makeView,
  type Project,
  type Task,
  updateProjectStatuses,
  type Workspace,
} from "@web/workspace/model";
import { goalUrl, projectUrl, Sidebar } from "@web/workspace/navigation";
import { ProjectScreen } from "@web/workspace/project-screen";
import { readWorkspace, saveWorkspace } from "@web/workspace/storage";
import { TaskPanel } from "@web/workspace/task-panel";
import { Empty } from "@web/workspace/views";
import { ArrowLeft, House, Layers, Plus, Search, Settings2, Sparkles, X } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { Link, useLocation, useNavigate, useParams, useSearchParams } from "react-router-dom";

const goalViews = [
  makeView("Board", "board", "Projects Board"),
  makeView("Table", "table", "Projects Table"),
  makeView("Roadmap", "roadmap"),
];
const selectionViews = [
  makeView("Table", "plan", "Plan"),
  makeView("Board", "board"),
  makeView("Roadmap", "roadmap"),
];
type Dialog = "search" | "settings" | "shortcuts" | "customize" | "picker";
type Creation = { kind: Kind; project?: string; status?: Task["status"] };

function selector(value: string | null) {
  return value ? value.split(",") : [];
}

export function WorkspacePage() {
  const [data, setData] = useState(readWorkspace);
  const [previous, setPrevious] = useState<Workspace>();
  const [notice, setNotice] = useState("");
  const [dialog, setDialog] = useState<Dialog>();
  const [create, setCreate] = useState<Creation>();
  const [menu, setMenu] = useState(false);
  const [ai, setAi] = useState(false);
  const [question, setQuestion] = useState("");
  const [dates, setDates] = useState<Task>();
  const location = useLocation();
  const navigate = useNavigate();
  const { goalId, projectId, taskId } = useParams();
  const [params, setParams] = useSearchParams();
  const selected = {
    goals: selector(params.get("goals")),
    projects: selector(params.get("projects")),
  };
  const selection = location.pathname === "/selection";
  const task = data.tasks.find((item) => item.id === (taskId ?? params.get("task")));
  const project = data.projects.find(
    (item) => item.id === (projectId ?? (taskId ? task?.project : undefined))
  );
  const goal = data.goals.find((item) => item.id === (goalId ?? project?.goal));
  const home = location.pathname === "/";
  const allGoals = location.pathname === "/goals";
  const isTask = Boolean(taskId);
  const views =
    project?.views ?? (selection && selected.projects.length > 0 ? selectionViews : goalViews);
  const count = selected.projects.length || selected.goals.length;
  const selectionName = selected.projects.length ? "Project" : "Goal";
  const title = isTask
    ? task?.title
    : ((project ?? goal)?.title ??
      (selection
        ? `${count} ${selectionName}${count === 1 ? "" : "s"}`
        : { "/": "Home", "/goals": "Goals" }[location.pathname]));
  const close = () => setDialog(undefined);
  const search = useCallback((assistant = false) => {
    setAi(assistant);
    setDialog("search");
  }, []);
  const add = (kind: Kind, project?: string, status?: Task["status"]) => {
    close();
    setMenu(false);
    setCreate({ kind, project, status });
  };

  useEffect(() => {
    document.documentElement.dataset.theme = data.theme;
    document.documentElement.dataset.density = data.density;
  }, [data.theme, data.density]);

  useEffect(() => {
    function shortcuts(event: KeyboardEvent) {
      const key = event.key.toLowerCase();
      if (event.ctrlKey || event.metaKey) {
        if (key === "k") {
          event.preventDefault();
          search();
        } else if (key === "j" && dialog === "search") {
          event.preventDefault();
          setAi(true);
        }
        return;
      }
      if (dialog || create || dates) return;
      if (event.key === "Escape") {
        const next = new URLSearchParams(params);
        next.delete("task");
        if (params.has("task")) setParams(next);
        setQuestion("");
        return;
      }
      if (
        event.altKey ||
        (event.target instanceof HTMLElement &&
          event.target.closest("input, textarea, select, [contenteditable]"))
      )
        return;
      const entry = views[Number(key) - 1];
      const actions: Record<string, () => void> = {
        "?": () => setDialog("shortcuts"),
        n: () => setCreate({ kind: "Task", project: projectId }),
        h: () => navigate("/"),
      };
      if (Object.hasOwn(actions, key)) actions[key]();
      else if (entry && (projectId || goalId || selection)) {
        const next = new URLSearchParams(params);
        next.set("view", entry.id);
        navigate(projectId ? projectUrl(projectId, entry.id) : `?${next}`);
      }
    }
    document.addEventListener("keydown", shortcuts);
    return () => document.removeEventListener("keydown", shortcuts);
  }, [
    create,
    dates,
    dialog,
    goalId,
    navigate,
    params,
    projectId,
    selection,
    setParams,
    views,
    search,
  ]);

  function commit(next: Workspace, message?: string) {
    try {
      const updated = updateProjectStatuses(next);
      saveWorkspace(updated);
      setPrevious(message ? data : undefined);
      setData(updated);
      setNotice(message ?? "");
    } catch {
      setNotice("The change could not be saved. Free storage space and try again.");
    }
  }

  function editTask(next: Task, place?: Placement) {
    const prior = data.tasks.find((item) => item.id === next.id);
    if (!prior || (!place && JSON.stringify(next) === JSON.stringify(prior))) return;
    const activity =
      prior.status === next.status
        ? next.activity
        : [{ id: crypto.randomUUID(), text: `Moved to ${next.status}` }, ...next.activity].slice(
            0,
            30
          );
    const updated = { ...next, activity };
    const tasks = place
      ? placeCard(data.tasks, updated, place)
      : data.tasks.map((item) => (item.id === next.id ? updated : item));
    if (
      tasks.every((item, index) => item.id === data.tasks[index].id) &&
      JSON.stringify(next) === JSON.stringify(prior)
    )
      return;
    commit({ ...data, tasks }, place ? "Task moved" : "Task updated");
  }

  function editProject(next: Project, place?: Placement) {
    const prior = data.projects.find((item) => item.id === next.id);
    if (!prior || !canMoveProject(prior, next.status)) return;
    const projects = place
      ? placeCard(data.projects, next, place)
      : data.projects.map((item) => (item.id === next.id ? next : item));
    commit({ ...data, projects }, place ? "Project moved" : undefined);
  }

  function openTask(item: Task) {
    const next = new URLSearchParams(params);
    next.set("task", item.id);
    setParams(next);
    setQuestion("");
  }

  function closeTask() {
    const next = new URLSearchParams(params);
    next.delete("task");
    setParams(next);
  }

  function select(next: typeof selected) {
    const query = new URLSearchParams();
    if (next.goals.length) query.set("goals", next.goals.join(","));
    if (next.projects.length) query.set("projects", next.projects.join(","));
    navigate(query.size ? `/selection?${query}` : "/goals");
  }

  function newItem(name: string, parent: string, template: string) {
    if (!create) return;
    const id = crypto.randomUUID();
    switch (create.kind) {
      case "Goal":
        commit({
          ...data,
          goals: [
            ...data.goals,
            { id, title: name, description: "", color: colors[data.goals.length % colors.length] },
          ],
        });
        navigate(goalUrl(id));
        break;
      case "Project": {
        const initial =
          template === "Kanban" ? "Board" : template === "Roadmap" ? "Roadmap" : "Table";
        const entries = [
          makeView("Table", "plan", "Plan"),
          makeView("Board", "board"),
          makeView("Roadmap", "roadmap"),
        ];
        const ordered = entries.sort(
          (a, b) => Number(b.layout === initial) - Number(a.layout === initial)
        );
        const item: Project = {
          id,
          title: name,
          goal: parent,
          description: "",
          status: create.status ?? "Todo",
          views: ordered,
        };
        commit({ ...data, projects: [...data.projects, item] });
        navigate(projectUrl(id, ordered[0].id));
        break;
      }
      case "View":
        if (project) {
          editProject({
            ...project,
            views: [
              ...project.views,
              makeView(layouts.find((layout) => layout === template) ?? "Table", id, name),
            ],
          });
          navigate(projectUrl(project.id, id));
        }
        break;
      case "Task": {
        const item = { ...makeTask(parent, name), status: create.status ?? "Todo" };
        commit({ ...data, tasks: [...data.tasks, item] }, "Task created");
        const next = data.projects.find((entry) => entry.id === parent);
        if (next) navigate(`${projectUrl(parent, next.views[0].id)}?task=${item.id}`);
        break;
      }
    }
    setCreate(undefined);
  }

  function removeTask(item: Task) {
    commit(
      {
        ...data,
        tasks: data.tasks
          .filter((entry) => entry.id !== item.id)
          .map((entry) =>
            entry.dependencies.includes(item.id)
              ? { ...entry, dependencies: entry.dependencies.filter((id) => id !== item.id) }
              : entry
          ),
      },
      "Task deleted"
    );
    if (isTask) navigate(projectUrl(item.project, project?.views[0].id));
    else closeTask();
  }

  const sidebar = {
    data,
    goal,
    project,
    selected,
    select,
    search: () => search(),
    settings: () => setDialog("settings"),
    help: () => setDialog("shortcuts"),
  };
  return (
    <div className="workspace">
      <PageTitle page={title ?? "Page Missing"} />
      <button
        type="button"
        className="skip-link"
        onClick={() => document.getElementById("workspace-content")?.focus()}
      >
        Skip to Content
      </button>
      <Sidebar {...sidebar} />
      <main id="workspace-content" tabIndex={-1} className="content">
        <div className="mobile-header">
          <button
            className="icon-button"
            type="button"
            aria-label={home ? "Open goals and projects" : "Back to goals"}
            onClick={() =>
              home ? setDialog("picker") : navigate(project && goal ? goalUrl(goal.id) : "/")
            }
          >
            <ArrowLeft size={18} />
          </button>
          <strong>{title}</strong>
          <button
            className="icon-button"
            type="button"
            aria-label="Settings"
            onClick={() => setDialog("settings")}
          >
            <Settings2 size={18} />
          </button>
        </div>
        {home ? (
          <Home
            data={data}
            edit={commit}
            open={openTask}
            add={() => setMenu(!menu)}
            customize={() => setDialog("customize")}
            searchAi={() => search(true)}
          />
        ) : allGoals ? (
          <>
            <header className="page-header">
              <h1>Goals</h1>
              <button type="button" className="primary" onClick={() => add("Goal")}>
                <Plus size={16} /> New Goal
              </button>
            </header>
            <GoalCards data={data} />
          </>
        ) : isTask && task ? (
          <>
            {project && (
              <Link className="text-button" to={projectUrl(project.id, project.views[0].id)}>
                <ArrowLeft size={15} /> {project.title}
              </Link>
            )}
            <TaskPanel
              key={task.id}
              task={task}
              data={data}
              edit={editTask}
              remove={() => removeTask(task)}
            />
          </>
        ) : title ? (
          <ProjectScreen
            title={title}
            data={data}
            goal={goal}
            project={project}
            views={views}
            selected={selected}
            add={add}
            openTask={openTask}
            editTask={editTask}
            editProject={editProject}
            setDates={setDates}
            ask={() => search(true)}
          />
        ) : (
          <Empty label="This item could not be found" action="Go Home" add={() => navigate("/")} />
        )}
        {menu && (
          <section className="new-menu" aria-label="Create item">
            {(["Task", "Project", "Goal"] as const).map((entry) => (
              <button type="button" key={entry} onClick={() => add(entry)}>
                <Plus size={15} /> New {entry}
              </button>
            ))}
          </section>
        )}
      </main>
      {task && !isTask && !question && (
        <TaskPanel
          key={task.id}
          task={task}
          data={data}
          close={closeTask}
          edit={editTask}
          remove={() => removeTask(task)}
        />
      )}
      {question && (
        <aside className="detail-panel detail-sheet ai-panel" aria-label="Ask AI">
          <header className="detail-tools">
            <Sparkles size={16} />
            <strong>Ask AI</strong>
            <button
              type="button"
              className="icon-button"
              aria-label="Close Ask AI"
              onClick={() => setQuestion("")}
            >
              <X size={16} />
            </button>
          </header>
          <p className="question">{question}</p>
          <p role="status">An AI provider has not been connected.</p>
        </aside>
      )}
      <nav className="mobile-nav" aria-label="Mobile navigation">
        <Link to="/" aria-current={home ? "page" : undefined}>
          <House size={20} /> Home
        </Link>
        <button type="button" aria-pressed={!home} onClick={() => setDialog("picker")}>
          <Layers size={20} /> Goals
        </button>
        <button type="button" onClick={() => search()}>
          <Search size={20} /> Search
        </button>
      </nav>
      {dialog === "picker" && <Sidebar {...sidebar} close={close} />}
      {dialog === "search" && (
        <Palette
          data={data}
          ai={ai}
          setAi={setAi}
          open={openTask}
          close={close}
          create={add}
          continueAi={(value) => {
            setQuestion(value);
            close();
          }}
        />
      )}
      {dialog === "shortcuts" && <Shortcuts close={close} />}
      {(dialog === "settings" || dialog === "customize") && (
        <Preferences data={data} save={commit} customize={dialog === "customize"} close={close} />
      )}
      {create && (
        <Create
          kind={create.kind}
          data={data}
          project={create.project ?? project?.id}
          goal={goal?.id}
          save={newItem}
          close={() => setCreate(undefined)}
        />
      )}
      {dates && <DateSheet task={dates} save={editTask} close={() => setDates(undefined)} />}
      {notice && (
        <div className="toast" role="status">
          {notice}
          {previous && (
            <button type="button" className="control" onClick={() => commit(previous)}>
              Undo
            </button>
          )}
          <button
            type="button"
            className="icon-button"
            aria-label="Dismiss notification"
            onClick={() => {
              setNotice("");
              setPrevious(undefined);
            }}
          >
            <X size={15} />
          </button>
        </div>
      )}
    </div>
  );
}
