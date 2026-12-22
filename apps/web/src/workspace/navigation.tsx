import { messages } from "@web/auth/messages";
import { useInstall } from "@web/pwa/controls";
import { initials, Modal } from "@web/workspace/controls";
import {
  ChevronDown,
  ChevronRight,
  CircleHelp,
  Ellipsis,
  House,
  Inbox,
  Layers,
  LogOut,
  Plus,
  Search,
  Settings,
} from "lucide-react";
import { type ReactNode, useId, useRef, useState } from "react";
import { Link } from "react-router-dom";

export const goalUrl = (id: string) => `/goals/${id}`;
export const projectUrl = (id: string, view = "plan") => `/projects/${id}/${view}`;
export const taskUrl = (id: string) => `/tasks/${id}`;

const logo = new URL("../../../../docs/brand/logo/svg/milestones-icon.svg", import.meta.url).href;

export type Selection = { goals: string[]; projects: string[] };
type TreeGoal = { id: string; title: string; color?: string };
type TreeProject = {
  id: string;
  title: string;
  goal: string | null;
  to: string;
  detail?: string;
  completed?: boolean;
};
export type TreeProps = {
  goals: TreeGoal[];
  projects: TreeProject[];
  goal?: string;
  project?: string;
  selected: Selection;
  select: (selection: Selection) => void;
  selectionLimit?: number;
  expansion: Readonly<Record<string, boolean>>;
  expand: (id: string, open: boolean) => void;
  add?: () => void;
  addDisabled?: boolean;
  close?: () => void;
};

type InboxEntry = { count: number; open: () => void };

const ungrouped = "ungrouped";

function toggle(values: string[], value: string) {
  return values.includes(value) ? values.filter((id) => id !== value) : [...values, value];
}

function groupProjects(projects: TreeProject[]) {
  const groups = new Map<string, TreeProject[]>();
  for (const project of projects) {
    const key = project.goal ?? ungrouped;
    const group = groups.get(key);
    if (group) group.push(project);
    else groups.set(key, [project]);
  }
  return groups;
}

export function GoalTree(props: TreeProps) {
  const { goals, projects, selected, select, add, addDisabled, close } = props;
  const groups = groupProjects(projects);
  const loose = groups.get(ungrouped);
  const count = selected.goals.length + selected.projects.length;
  return (
    <div className="tree">
      {!close && (
        <div className="tree-top">
          <span className="tree-heading">Goals and Projects</span>
          {count > 0 && (
            <button
              type="button"
              className="text-button"
              onClick={() => select({ goals: [], projects: [] })}
            >
              Clear
            </button>
          )}
          {add && (
            <button
              type="button"
              className="icon-button"
              aria-label="Add Goal"
              disabled={addDisabled}
              onClick={add}
            >
              <Plus size={15} aria-hidden />
            </button>
          )}
        </div>
      )}
      <Link to="/goals" className="tree-link" onClick={close}>
        <Layers size={14} aria-hidden /> All Goals
      </Link>
      {goals.map((item) => (
        <TreeGroup key={item.id} item={item} projects={groups.get(item.id) ?? []} tree={props} />
      ))}
      {loose && (
        <TreeGroup item={{ id: ungrouped, title: "No Goal" }} projects={loose} tree={props} />
      )}
    </div>
  );
}

function TreeGroup({
  item,
  projects,
  tree,
}: {
  item: TreeGoal;
  projects: TreeProject[];
  tree: TreeProps;
}) {
  const { goal, project, selected, select, selectionLimit, expansion, expand, close } = tree;
  const [showCompleted, setShowCompleted] = useState(false);
  const real = item.id !== ungrouped;
  const picked = projects.filter((entry) => selected.projects.includes(entry.id));
  const current = real ? item.id === goal : projects.some((entry) => entry.id === project);
  const open = expansion[item.id] ?? (current || picked.length > 0 || Boolean(close));
  const full =
    selectionLimit !== undefined &&
    selected.goals.length + selected.projects.length >= selectionLimit;
  const visible = projects.filter(
    (entry) => showCompleted || !entry.completed || entry.id === project || picked.includes(entry)
  );
  const hidden = projects.length - visible.length;
  const checked = selected.goals.includes(item.id);
  return (
    <div>
      <div className={real && current && !project ? "tree-row active" : "tree-row"}>
        <button
          type="button"
          aria-label={`${open ? "Collapse" : "Expand"} ${item.title}`}
          aria-expanded={open}
          className="tree-toggle"
          onClick={() => expand(item.id, !open)}
        >
          {open ? <ChevronDown size={12} /> : <ChevronRight size={12} />}
        </button>
        {real ? (
          <>
            <input
              type="checkbox"
              style={{ accentColor: item.color }}
              aria-label={`Select goal ${item.title}`}
              checked={checked}
              disabled={!checked && full}
              ref={(box) => {
                if (box) box.indeterminate = picked.length > 0 && !checked;
              }}
              onChange={() => select({ ...selected, goals: toggle(selected.goals, item.id) })}
            />
            <Link to={goalUrl(item.id)} onClick={close}>
              {item.title}
            </Link>
          </>
        ) : (
          <span className="tree-heading">{item.title}</span>
        )}
        <small>{projects.length}</small>
      </div>
      {open &&
        visible.map((entry) => (
          <div
            key={entry.id}
            className={
              entry.id === project ? "tree-row project-row active" : "tree-row project-row"
            }
          >
            <input
              type="checkbox"
              aria-label={`Select project ${entry.title}`}
              checked={selected.projects.includes(entry.id)}
              disabled={!selected.projects.includes(entry.id) && full}
              onChange={() =>
                select({ ...selected, projects: toggle(selected.projects, entry.id) })
              }
            />
            <Link to={entry.to} onClick={close}>
              {entry.title}
            </Link>
            {entry.detail && <small>{entry.detail}</small>}
          </div>
        ))}
      {open && (hidden > 0 || showCompleted) && (
        <button
          type="button"
          className="tree-row project-row tree-more"
          onClick={() => setShowCompleted(!showCompleted)}
        >
          {showCompleted ? "Hide Completed" : `Show ${hidden} Completed`}
        </button>
      )}
    </div>
  );
}

export function Sidebar({
  home,
  search,
  inbox,
  account,
  ...tree
}: Omit<TreeProps, "close"> & {
  home: boolean;
  search?: () => void;
  inbox?: InboxEntry;
  account: ReactNode;
}) {
  return (
    <aside className="sidebar">
      <Link to="/" className="wordmark">
        <img alt="" src={logo} /> Milestones
      </Link>
      <button
        type="button"
        className="sidebar-search"
        aria-keyshortcuts="Control+K"
        disabled={!search}
        onClick={search}
      >
        <Search size={14} aria-hidden /> Search <kbd aria-hidden>Ctrl K</kbd>
      </button>
      <nav className="sidebar-nav" aria-label="Goals and projects">
        <Link to="/" className={home ? "tree-link active" : "tree-link"}>
          <House size={15} aria-hidden /> Home
        </Link>
        {inbox && (
          <button type="button" className="tree-link" onClick={inbox.open}>
            <Inbox size={15} aria-hidden /> Inbox
            {inbox.count > 0 && <span className="count">{inbox.count}</span>}
          </button>
        )}
        <GoalTree {...tree} />
      </nav>
      {account}
    </aside>
  );
}

export function InboxButton({ count, open }: InboxEntry) {
  return (
    <button
      type="button"
      className="icon-button"
      aria-label={count ? `Inbox, ${count} waiting` : "Inbox"}
      onClick={open}
    >
      <Inbox size={18} aria-hidden />
      {count > 0 && <span className="count">{count}</span>}
    </button>
  );
}

export function GoalPicker({ close, ...tree }: TreeProps & { close: () => void }) {
  const { goals, projects } = tree.selected;
  const count = projects.length || goals.length;
  const kind = projects.length ? "Project" : "Goal";
  return (
    <Modal title="Goals and Projects" variant="goal-picker" close={close}>
      <GoalTree {...tree} close={close} />
      <div className="picker-actions">
        {count > 0 && (
          <button
            type="button"
            className="control"
            onClick={() => tree.select({ goals: [], projects: [] })}
          >
            Clear
          </button>
        )}
        <button type="button" className="primary" onClick={close}>
          {count ? `Show ${count} ${kind}${count === 1 ? "" : "s"}` : "Done"}
        </button>
      </div>
    </Modal>
  );
}

export function MobileNav({
  home,
  goals,
  search,
}: {
  home: boolean;
  goals: () => void;
  search?: () => void;
}) {
  return (
    <nav className="mobile-nav" aria-label="Mobile navigation">
      <Link to="/" aria-current={home ? "page" : undefined}>
        <House size={20} aria-hidden /> Home
      </Link>
      <button
        type="button"
        aria-label="Open goals and projects"
        aria-pressed={!home}
        onClick={goals}
      >
        <Layers size={20} aria-hidden /> Goals
      </button>
      <button type="button" disabled={!search} onClick={search}>
        <Search size={20} aria-hidden /> Search
      </button>
    </nav>
  );
}

export function AccountMenu({
  name,
  settings,
  help,
  signOut,
}: {
  name: string;
  settings: () => void;
  help: () => void;
  signOut?: () => void;
}) {
  const install = useInstall();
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
        {initials(name)}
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
