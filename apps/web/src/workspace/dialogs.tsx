import { Modal, submitTitle } from "@web/workspace/controls";
import {
  canMoveProject,
  layouts,
  type Project,
  statuses,
  type Task,
  type Workspace,
} from "@web/workspace/model";
import { goalUrl, projectUrl } from "@web/workspace/navigation";
import { ArrowDown, ArrowUp, Command, FileText, Goal, Plus, Search, Sparkles } from "lucide-react";
import { useState } from "react";
import { Link } from "react-router-dom";

export type Kind = "Task" | "Goal" | "Project" | "View";

export function Create({
  kind,
  data,
  project,
  goal,
  close,
  save,
}: {
  kind: Kind;
  data: Workspace;
  project?: string;
  goal?: string;
  close: () => void;
  save: (title: string, parent: string, template: string) => void;
}) {
  return (
    <Modal title={`New ${kind}`} close={close} variant="small-dialog">
      <form
        className="dialog-form"
        onSubmit={(event) => {
          const fields = new FormData(event.currentTarget);
          submitTitle(event, (title) =>
            save(title, String(fields.get("parent") ?? ""), String(fields.get("template") ?? ""))
          );
        }}
      >
        <label>
          {kind} Name
          <input name="title" maxLength={160} required />
        </label>
        {kind === "Task" && (
          <label>
            Project
            <select name="parent" defaultValue={project} required>
              <option value="">Choose a project</option>
              {data.projects.map((item) => (
                <option key={item.id} value={item.id}>
                  {item.title}
                </option>
              ))}
            </select>
          </label>
        )}
        {kind === "Project" && (
          <>
            <label>
              Goal
              <select name="parent" defaultValue={goal} required>
                <option value="">Choose a goal</option>
                {data.goals.map((item) => (
                  <option key={item.id} value={item.id}>
                    {item.title}
                  </option>
                ))}
              </select>
            </label>
            <label>
              Template
              <select name="template">
                <option>Blank Project</option>
                <option>Kanban</option>
                <option>Roadmap</option>
                <option>Feature Release</option>
                <option>Personal Goals</option>
              </select>
            </label>
          </>
        )}
        {kind === "View" && (
          <label>
            Layout
            <select name="template">
              {layouts.map((layout) => (
                <option key={layout}>{layout}</option>
              ))}
            </select>
          </label>
        )}
        <div className="form-actions">
          <button type="button" className="control" onClick={close}>
            Cancel
          </button>
          <button type="submit" className="primary">
            Create {kind}
          </button>
        </div>
      </form>
    </Modal>
  );
}

export function Palette({
  data,
  ai,
  setAi,
  open,
  close,
  create,
  continueAi,
}: {
  data: Workspace;
  ai: boolean;
  setAi: (value: boolean) => void;
  open: (task: Task) => void;
  close: () => void;
  create: (kind: Kind) => void;
  continueAi: (question: string) => void;
}) {
  const [query, setQuery] = useState("");
  const term = query.trim().toLowerCase();
  const tasks = data.tasks.filter((item) => item.title.toLowerCase().includes(term)).slice(0, 6);
  const projects = data.projects
    .filter((item) => item.title.toLowerCase().includes(term))
    .slice(0, 5);
  const goals = data.goals.filter((item) => item.title.toLowerCase().includes(term)).slice(0, 4);
  return (
    <Modal title="Search" close={close} variant="palette">
      <div className="palette-tabs">
        <button type="button" aria-pressed={!ai} onClick={() => setAi(false)}>
          <Search size={15} /> Search <kbd>Ctrl K</kbd>
        </button>
        <button type="button" aria-pressed={ai} onClick={() => setAi(true)}>
          <Sparkles size={15} /> Ask AI <kbd>Ctrl J</kbd>
        </button>
      </div>
      <form
        className="palette-input"
        onSubmit={(event) => {
          event.preventDefault();
          if (ai && query.trim()) continueAi(query.trim());
          if (!ai && tasks[0] && term) {
            open(tasks[0]);
            close();
          }
        }}
      >
        {ai ? <Sparkles size={18} /> : <Search size={18} />}
        <input
          type="search"
          aria-label={ai ? "Ask AI" : "Search tasks, projects and goals"}
          placeholder={ai ? "Ask about your workspace" : "Search tasks, projects and goals"}
          value={query}
          maxLength={300}
          ref={(input) => input?.focus()}
          onChange={(event) => setQuery(event.currentTarget.value)}
        />
        {ai && (
          <button className="primary" type="submit" disabled={!term}>
            Continue in Panel
          </button>
        )}
      </form>
      {!ai && (
        <div className="palette-results">
          {tasks.length > 0 && (
            <section>
              <h3>Tasks</h3>
              {tasks.map((task) => (
                <button
                  type="button"
                  key={task.id}
                  onClick={() => {
                    open(task);
                    close();
                  }}
                >
                  <FileText size={15} /> {task.title}
                  <small>{data.projects.find((item) => item.id === task.project)?.title}</small>
                </button>
              ))}
            </section>
          )}
          {projects.length > 0 && (
            <section>
              <h3>Projects</h3>
              {projects.map((project) => (
                <Link
                  key={project.id}
                  to={projectUrl(project.id, project.views[0].id)}
                  onClick={close}
                >
                  <span className="dot" /> {project.title}
                </Link>
              ))}
            </section>
          )}
          {goals.length > 0 && (
            <section>
              <h3>Goals</h3>
              {goals.map((goal) => (
                <Link key={goal.id} to={goalUrl(goal.id)} onClick={close}>
                  <Goal size={15} /> {goal.title}
                </Link>
              ))}
            </section>
          )}
          {tasks.length + projects.length + goals.length === 0 && (
            <p className="empty">No results for “{query}”</p>
          )}
          <section>
            <h3>Actions</h3>
            {(["Task", "Goal", "Project"] as const).map((kind) => (
              <button key={kind} type="button" onClick={() => create(kind)}>
                <Plus size={15} /> New {kind}
              </button>
            ))}
          </section>
        </div>
      )}
    </Modal>
  );
}

const shortcuts = [
  ["Search", "Ctrl / ⌘ K"],
  ["Ask AI in Search", "Ctrl / ⌘ J"],
  ["Keyboard Shortcuts", "Shift ?"],
  ["New Task", "N"],
  ["Home", "H"],
  ["Table / Board / Roadmap", "1 / 2 / 3"],
  ["Move a Board Card", "Arrow keys on its move button"],
  ["Move or Resize a Roadmap Bar", "← / → (Shift for 7 days)"],
  ["Close Panel", "Esc"],
];

export function Shortcuts({
  close,
  entries = shortcuts,
}: {
  close: () => void;
  entries?: string[][];
}) {
  const [query, setQuery] = useState("");
  return (
    <Modal title="Keyboard Shortcuts" close={close}>
      <div className="dialog-form">
        <label>
          Find a Shortcut
          <input
            type="search"
            value={query}
            onChange={(event) => setQuery(event.currentTarget.value)}
          />
        </label>
        <dl className="shortcuts">
          {entries
            .filter(([action]) => action.toLowerCase().includes(query.toLowerCase()))
            .map(([action, key]) => (
              <div key={action}>
                <dt>{action}</dt>
                <dd>
                  <kbd>
                    <Command size={12} aria-hidden="true" /> {key}
                  </kbd>
                </dd>
              </div>
            ))}
        </dl>
      </div>
    </Modal>
  );
}

export function Preferences({
  close,
  data,
  save,
  customize,
}: {
  close: () => void;
  data: Workspace;
  save: (data: Workspace) => void;
  customize: boolean;
}) {
  function move(index: number, offset: number) {
    const next = [...data.home];
    const other = index + offset;
    [next[index], next[other]] = [next[other], next[index]];
    save({ ...data, home: next });
  }

  return (
    <Modal title={customize ? "Customize Home" : "Settings"} close={close} variant="small-dialog">
      <div className="dialog-form">
        {customize ? (
          data.home.map((section, index) => (
            <div className="custom-section" key={section}>
              <strong>{section}</strong>
              <button
                type="button"
                className="icon-button"
                disabled={index === 0}
                aria-label={`Move ${section} up`}
                onClick={() => move(index, -1)}
              >
                <ArrowUp size={15} />
              </button>
              <button
                type="button"
                className="icon-button"
                disabled={index === data.home.length - 1}
                aria-label={`Move ${section} down`}
                onClick={() => move(index, 1)}
              >
                <ArrowDown size={15} />
              </button>
            </div>
          ))
        ) : (
          <Appearance data={data} save={save} />
        )}
        <button type="button" className="primary" onClick={close}>
          Done
        </button>
      </div>
    </Modal>
  );
}

export function DateSheet({
  task,
  close,
  save,
}: {
  task: Task;
  close: () => void;
  save: (task: Task) => void;
}) {
  const [start, setStart] = useState(task.start);
  return (
    <Modal title={task.title} close={close} variant="date-sheet small-dialog">
      <form
        className="dialog-form"
        onSubmit={(event) => {
          event.preventDefault();
          const form = new FormData(event.currentTarget);
          save({ ...task, start, due: String(form.get("due") ?? "") });
          close();
        }}
      >
        <div className="date-fields">
          <label>
            Start
            <input
              type="date"
              value={start}
              onChange={(event) => setStart(event.currentTarget.value)}
            />
          </label>
          <label>
            Due
            <input name="due" type="date" min={start || undefined} defaultValue={task.due} />
          </label>
        </div>
        <div className="form-actions">
          <button type="button" className="control" onClick={close}>
            Cancel
          </button>
          <button type="submit" className="primary">
            Save Dates
          </button>
        </div>
      </form>
    </Modal>
  );
}

export function ProjectOptions({
  project,
  save,
}: {
  project: Project;
  save: (project: Project) => void;
}) {
  return (
    <label className="project-state">
      Project Status
      <select
        value={project.status}
        disabled={project.status === "Done"}
        title="Completes when all tasks are done."
        onChange={(event) =>
          save({
            ...project,
            status: statuses[event.currentTarget.selectedIndex],
          })
        }
      >
        {statuses.map((status) => (
          <option key={status} value={status} disabled={!canMoveProject(project, status)}>
            {status === "Todo" ? "Icebox" : status}
          </option>
        ))}
      </select>
    </label>
  );
}

export type AppearanceSettings = Pick<Workspace, "theme" | "density">;

export function Appearance<T extends AppearanceSettings>({
  data,
  save,
}: {
  data: T;
  save: (data: T) => void;
}) {
  return (
    <>
      <label>
        Theme
        <select
          value={data.theme}
          onChange={(event) =>
            save({
              ...data,
              theme: (["System", "Light", "Dark", "High Contrast"] as const)[
                event.currentTarget.selectedIndex
              ],
            })
          }
        >
          {["System", "Light", "Dark", "High Contrast"].map((theme) => (
            <option key={theme}>{theme}</option>
          ))}
        </select>
      </label>
      <label>
        Density
        <select
          value={data.density}
          onChange={(event) =>
            save({
              ...data,
              density: event.currentTarget.selectedIndex === 0 ? "Compact" : "Comfortable",
            })
          }
        >
          <option>Compact</option>
          <option>Comfortable</option>
        </select>
      </label>
    </>
  );
}
