import { messages } from "@web/auth/messages";
import { useInstall } from "@web/pwa/controls";
import type { Goal, Project, Workspace } from "@web/workspace/model";
import {
  ChevronDown,
  ChevronRight,
  CircleHelp,
  Ellipsis,
  House,
  Layers,
  LogOut,
  Search,
  Settings,
  X,
} from "lucide-react";
import { useId, useRef, useState } from "react";
import { Link } from "react-router-dom";

export const goalUrl = (id: string) => `/goals/${id}`;
export const projectUrl = (id: string, view = "plan") => `/projects/${id}/${view}`;
export const taskUrl = (id: string) => `/tasks/${id}`;

type Selection = { goals: string[]; projects: string[] };
type Props = {
  data: Workspace;
  goal?: Goal;
  project?: Project;
  selected: Selection;
  select: (selection: Selection) => void;
  search: () => void;
  settings: () => void;
  help: () => void;
  close?: () => void;
};

function toggle(values: string[], value: string) {
  return values.includes(value) ? values.filter((id) => id !== value) : [...values, value];
}

const logo = new URL("../../../../docs/brand/logo/svg/milestones-icon.svg", import.meta.url).href;

export function Sidebar({
  data,
  goal,
  project,
  selected,
  select,
  search,
  settings,
  help,
  close,
}: Props) {
  const [expanded, setExpanded] = useState<string[]>([]);
  const [collapsed, setCollapsed] = useState<string[]>([]);
  const count = selected.goals.length + selected.projects.length;
  return (
    <aside className={close ? "sidebar picker" : "sidebar"} aria-label="Goals and projects">
      {close ? (
        <header className="picker-title">
          <button type="button" className="icon-button" aria-label="Close picker" onClick={close}>
            <X size={17} />
          </button>
          <strong>Goals and Projects</strong>
          <button
            type="button"
            className="text-button"
            onClick={() => select({ goals: [], projects: [] })}
          >
            Clear
          </button>
        </header>
      ) : (
        <>
          <Link to="/" className="wordmark">
            <img alt="" src={logo} /> Milestones
          </Link>
          <button type="button" className="sidebar-search" onClick={search}>
            <Search size={14} /> Search <kbd>Ctrl K</kbd>
          </button>
          <Link to="/" className={goal || project || count ? "tree-link" : "tree-link active"}>
            <House size={15} /> Home
          </Link>
        </>
      )}
      <div className="tree">
        <div className="tree-top">
          <Link to="/goals" className="tree-link" onClick={close}>
            <Layers size={14} /> All Goals
          </Link>
          {!close && count > 0 && (
            <button
              type="button"
              className="text-button"
              onClick={() => select({ goals: [], projects: [] })}
            >
              Clear
            </button>
          )}
        </div>
        {data.goals.map((item) => {
          const projects = data.projects.filter((entry) => entry.goal === item.id);
          const active = item.id === goal?.id;
          const open =
            (active ||
              expanded.includes(item.id) ||
              selected.goals.includes(item.id) ||
              selected.projects.some((id) => projects.some((entry) => entry.id === id))) &&
            !collapsed.includes(item.id);
          const partial = projects.some((entry) => selected.projects.includes(entry.id));
          return (
            <div key={item.id}>
              <div className={active && !project ? "tree-row active" : "tree-row"}>
                <button
                  type="button"
                  aria-label={`${open ? "Collapse" : "Expand"} ${item.title}`}
                  aria-expanded={open}
                  className="tree-toggle"
                  onClick={() => {
                    if (open) setCollapsed([...collapsed, item.id]);
                    else {
                      setCollapsed(collapsed.filter((id) => id !== item.id));
                      setExpanded([...expanded, item.id]);
                    }
                  }}
                >
                  {open ? <ChevronDown size={12} /> : <ChevronRight size={12} />}
                </button>
                <input
                  type="checkbox"
                  style={{ accentColor: item.color }}
                  aria-label={`Select goal ${item.title}`}
                  checked={selected.goals.includes(item.id)}
                  ref={(box) => {
                    if (box) box.indeterminate = partial && !box.checked;
                  }}
                  onChange={() => select({ ...selected, goals: toggle(selected.goals, item.id) })}
                />
                <Link to={goalUrl(item.id)} onClick={close}>
                  {item.title}
                </Link>
                <small>{projects.length}</small>
              </div>
              {open &&
                projects.map((item) => (
                  <div
                    key={item.id}
                    className={
                      item.id === project?.id
                        ? "tree-row project-row active"
                        : "tree-row project-row"
                    }
                  >
                    <input
                      type="checkbox"
                      aria-label={`Select project ${item.title}`}
                      checked={selected.projects.includes(item.id)}
                      onChange={() =>
                        select({ ...selected, projects: toggle(selected.projects, item.id) })
                      }
                    />
                    <Link to={projectUrl(item.id, item.views[0].id)} onClick={close}>
                      {item.title}
                    </Link>
                  </div>
                ))}
            </div>
          );
        })}
      </div>
      {close ? (
        <button type="button" className="primary picker-confirm" onClick={close}>
          {count
            ? `Show ${selected.projects.length || selected.goals.length} ${selected.projects.length ? "Projects" : "Goals"}`
            : "Done"}
        </button>
      ) : (
        <AccountMenu name="Jane Doe" settings={settings} help={help} />
      )}
    </aside>
  );
}

export function AccountMenu({
  name,
  settings,
  help,
  signOut,
}: Pick<Props, "settings" | "help"> & { name: string; signOut?: () => void }) {
  const install = useInstall();
  const initials = name
    .trim()
    .split(/\s+/)
    .slice(0, 2)
    .map((word) => Array.from(word)[0])
    .join("")
    .toUpperCase();
  const accountMenuId = useId();
  const accountMenu = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);

  function openAccountAction(action: () => void) {
    accountMenu.current?.hidePopover();
    trigger.current?.focus();
    action();
  }

  return (
    <div className="sidebar-footer">
      <span className="avatar" aria-hidden="true">
        {initials}
      </span>
      <span className="truncate">{name}</span>
      <button
        type="button"
        className="icon-button"
        aria-label={`${name} menu`}
        popoverTarget={accountMenuId}
        ref={trigger}
      >
        <Ellipsis size={17} />
      </button>
      <div id={accountMenuId} ref={accountMenu} className="account-menu" popover="auto">
        <button type="button" className="tree-link" onClick={() => openAccountAction(settings)}>
          <Settings size={15} /> Settings
        </button>
        <button type="button" className="tree-link" onClick={() => openAccountAction(help)}>
          <CircleHelp size={15} /> Help
        </button>
        {install && (
          <button type="button" className="tree-link" onClick={() => openAccountAction(install)}>
            Install Milestones
          </button>
        )}
        {signOut && (
          <button type="button" className="tree-link" onClick={() => openAccountAction(signOut)}>
            <LogOut size={15} /> {messages.signOut}
          </button>
        )}
      </div>
    </div>
  );
}
