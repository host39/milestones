import { Progress, StatusPill } from "@web/workspace/controls";
import { FilterBar, filterTasks } from "@web/workspace/filters";
import {
  formatDate,
  type Project,
  ranges,
  type Task,
  taskCounts,
  today,
  type Workspace,
} from "@web/workspace/model";
import { goalUrl, projectUrl } from "@web/workspace/navigation";
import { blocked } from "@web/workspace/views";
import { Goal, Plus, Settings2 } from "lucide-react";
import { type CSSProperties, type ReactNode, useState } from "react";
import { Link } from "react-router-dom";

export function GoalCounts({ projects }: { projects: Pick<Project, "status">[] }) {
  return (
    <div className="goal-counts">
      <span>
        <strong>{projects.filter((project) => project.status === "Todo").length}</strong>
        <small>Open</small>
      </span>
      <span>
        <strong>{projects.filter((project) => project.status === "In Progress").length}</strong>
        <small>In Progress</small>
      </span>
      <span>
        <strong>{projects.filter((project) => project.status === "Done").length}</strong>
        <small>Completed</small>
      </span>
    </div>
  );
}

export function GoalCards({
  data,
}: {
  data: {
    goals: { id: string; title: string; description: string; color?: string; state?: ReactNode }[];
    projects: Pick<Project, "status" | "goal">[];
  };
}) {
  const groups = new Map<string, Pick<Project, "status">[]>();
  for (const project of data.projects) {
    const group = groups.get(project.goal);
    if (group) group.push(project);
    else groups.set(project.goal, [project]);
  }
  return (
    <div className="goal-cards">
      {data.goals.map((goal) => (
        <Link
          className="goal-card"
          key={goal.id}
          to={goalUrl(goal.id)}
          style={{ "--project-color": goal.color } as CSSProperties}
        >
          <span className="goal-title">
            <span className="goal-icon">
              <Goal size={17} />
            </span>
            <strong>{goal.title}</strong>
            {goal.state}
          </span>
          <small>{goal.description}</small>
          <GoalCounts projects={groups.get(goal.id) ?? []} />
        </Link>
      ))}
    </div>
  );
}

type Props = {
  data: Workspace;
  edit: (data: Workspace) => void;
  open: (task: Task) => void;
  add: () => void;
  customize: () => void;
};
export function within(date: string, range: (typeof ranges)[number]) {
  if (range === "All Dates") return true;
  if (!date) return false;
  if (range === "This Month") return date <= `${today.slice(0, 7)}-31`;
  const end = new Date(Date.parse(today) + 6 * 86_400_000).toISOString().slice(0, 10);
  return date <= end;
}

export function RangeSelect<Value extends string>({
  label,
  value,
  options,
  change,
}: {
  label: string;
  value: Value;
  options: readonly Value[];
  change: (value: Value) => void;
}) {
  return (
    <select
      aria-label={label}
      value={value}
      onChange={(event) => change(options[event.currentTarget.selectedIndex])}
    >
      {options.map((item) => (
        <option key={item}>{item}</option>
      ))}
    </select>
  );
}

export function HomeHeader({
  customize,
  add,
  children,
}: {
  customize: () => void;
  add: ReactNode;
  children?: ReactNode;
}) {
  return (
    <header className="page-header home-header">
      <div>
        <p className="eyebrow">
          {new Intl.DateTimeFormat("en-GB", {
            weekday: "long",
            day: "numeric",
            month: "long",
          }).format(new Date())}
        </p>
        <h1>Home</h1>
      </div>
      <div className="header-actions">
        {children}
        <button type="button" className="control" onClick={customize}>
          <Settings2 size={15} aria-hidden /> Customize Home
        </button>
        {add}
      </div>
    </header>
  );
}

export function NewButton({ add, disabled }: { add: () => void; disabled?: boolean }) {
  return (
    <button type="button" className="primary" disabled={disabled} onClick={add}>
      <Plus size={16} aria-hidden /> New
    </button>
  );
}

export function Home({ data, edit, open, add, customize }: Props) {
  const [expanded, setExpanded] = useState(false);
  const [filter, setFilter] = useState("status:open");
  const tasks = filterTasks(data.tasks, data, filter)
    .filter((task) => task.due && within(task.due, data.ranges["Tasks Due"]))
    .sort((a, b) => a.due.localeCompare(b.due));
  const overdue = tasks.filter((task) => task.due < today);
  const upcoming = tasks.filter((task) => task.due >= today);
  const projects = data.projects.filter(
    (item) =>
      item.status === "In Progress" &&
      (data.ranges.Projects === "All Dates" ||
        data.tasks.some(
          (task) => task.project === item.id && within(task.due, data.ranges.Projects)
        ))
  );
  const range = (section: "Tasks Due" | "Projects") => (
    <RangeSelect
      label={`${section} range`}
      value={data.ranges[section]}
      options={ranges}
      change={(value) => edit({ ...data, ranges: { ...data.ranges, [section]: value } })}
    />
  );
  return (
    <>
      <HomeHeader customize={customize} add={<NewButton add={add} />} />
      <div
        className="home-sections"
        data-default={data.home.join(",") === "Goals,Tasks Due,Projects"}
      >
        {data.home.map((section) => {
          if (section === "Goals")
            return (
              <section key={section} className="home-goals">
                <header className="section-heading">
                  <h2>Goals</h2>
                  <Link to="/goals">All Goals</Link>
                </header>
                <GoalCards data={data} />
              </section>
            );
          if (section === "Projects")
            return (
              <section key={section} className="home-projects">
                <header className="section-heading">
                  <h2>Projects</h2>
                  {range(section)}
                </header>
                <div className="dashboard-projects">
                  {projects.map((project) => {
                    const goal = data.goals.find((item) => item.id === project.goal);
                    const items = data.tasks.filter((task) => task.project === project.id);
                    const risk = items.some(
                      (task) => task.status !== "Done" && task.due && task.due < today
                    );
                    return (
                      <Link
                        key={project.id}
                        to={projectUrl(project.id, project.views[0].id)}
                        className="dashboard-project"
                      >
                        <span className="card-title">
                          <strong>{project.title}</strong>
                          <small className={risk ? "risk" : "on-track"}>
                            {risk ? "At Risk" : "On Track"}
                          </small>
                        </span>
                        <Progress {...taskCounts(items)} />
                        <small
                          className="project-mark"
                          style={{ "--project-color": goal?.color } as CSSProperties}
                        >
                          {goal?.title}
                        </small>
                      </Link>
                    );
                  })}
                  {projects.length === 0 && <p className="empty">No projects in progress</p>}
                </div>
              </section>
            );
          return (
            <section key={section} className="home-tasks">
              <header className="section-heading">
                <h2>Tasks Due</h2>
                {range(section)}
              </header>
              <FilterBar value={filter} onChange={setFilter} />
              <div className="dashboard-tasks" data-expanded={expanded}>
                <div className="dashboard-row dashboard-labels">
                  <span>Task</span>
                  <span>Project</span>
                  <span>Status</span>
                  <span>Due</span>
                </div>
                {[
                  { label: "Overdue", tasks: overdue },
                  { label: data.ranges[section], tasks: upcoming },
                ]
                  .filter((group) => group.tasks.length > 0)
                  .map((group) => (
                    <div key={group.label}>
                      <h3>
                        {group.label} <span className="count">{group.tasks.length}</span>
                      </h3>
                      {group.tasks.map((task, index) => {
                        const project = data.projects.find((item) => item.id === task.project);
                        const goal = data.goals.find((item) => item.id === project?.goal);
                        return (
                          <div
                            className="dashboard-row"
                            key={task.id}
                            data-extra={index + (task.due >= today ? overdue.length : 0) >= 4}
                          >
                            <span className="task-cell">
                              <input
                                type="checkbox"
                                aria-label={`Mark ${task.title} done`}
                                checked={task.status === "Done"}
                                onChange={() =>
                                  edit({
                                    ...data,
                                    tasks: data.tasks.map((item) =>
                                      item.id === task.id
                                        ? {
                                            ...item,
                                            status: item.status === "Done" ? "Todo" : "Done",
                                          }
                                        : item
                                    ),
                                  })
                                }
                              />
                              <button
                                type="button"
                                className="task-name"
                                onClick={() => open(task)}
                              >
                                {task.title}
                              </button>
                            </span>
                            <small
                              className="project-mark"
                              style={{ "--project-color": goal?.color } as CSSProperties}
                            >
                              {project?.title}
                            </small>
                            <StatusPill status={task.status} blocked={blocked(task, data.tasks)} />
                            <small className={task.due < today ? "risk" : ""}>
                              {formatDate(task.due)}
                            </small>
                          </div>
                        );
                      })}
                    </div>
                  ))}
                {tasks.length > 4 && (
                  <button
                    type="button"
                    className="add-row mobile-more"
                    onClick={() => setExpanded(!expanded)}
                  >
                    {expanded ? "Show Less" : `Show ${tasks.length - 4} More`}
                  </button>
                )}
                {tasks.length === 0 && <p className="empty">No tasks due in this range</p>}
                <button type="button" className="add-row" onClick={add}>
                  <Plus size={14} /> Add Task
                </button>
              </div>
            </section>
          );
        })}
      </div>
    </>
  );
}
