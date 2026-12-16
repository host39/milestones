import { type Project, type Task, today, type Workspace } from "@web/workspace/model";
import { ListFilter, Sparkles } from "lucide-react";

export function filterTasks(tasks: Task[], data: Workspace, filter: string) {
  const tokens = [...filter.matchAll(/(?:[^\s"]|"[^"]*")+/g)].map(([token]) =>
    token.toLowerCase().replaceAll('"', "")
  );
  return tasks.filter((task) => {
    const project = data.projects.find((value) => value.id === task.project);
    const goal = data.goals.find((value) => value.id === project?.goal);
    return tokens.every((token) => matchesTask(token, task, project?.title, goal?.title));
  });
}

function matchesTask(token: string, task: Task, project?: string, goal?: string) {
  const colon = token.indexOf(":");
  if (colon < 0) return `${task.title} ${task.labels.join(" ")}`.toLowerCase().includes(token);
  const key = token.slice(0, colon);
  const value = token.slice(colon + 1);
  if (!value) return true;
  if (key === "status" && value === "open") return task.status !== "Done";
  if (key === "due" && value === "overdue")
    return Boolean(task.due && task.due < today && task.status !== "Done");

  const values: Record<string, string | undefined> = {
    status: task.status,
    priority: task.priority,
    goal,
    project,
    label: task.labels.join(","),
    due: task.due,
  };
  return Object.hasOwn(values, key) && values[key]?.toLowerCase().includes(value);
}

export function filterProjects(projects: Project[], data: Workspace, filter: string) {
  return projects.filter((project) => {
    const query = filter.trim().toLowerCase();
    if (query.startsWith("status:")) {
      const value = query.slice(7).replaceAll('"', "");
      return value === "open"
        ? project.status !== "Done"
        : project.status.toLowerCase().startsWith(value);
    }
    return `${project.title} ${data.goals.find((goal) => goal.id === project.goal)?.title ?? ""}`
      .toLowerCase()
      .includes(query);
  });
}

export function FilterBar({
  value,
  onChange,
  ask,
  children,
}: {
  value: string;
  onChange: (filter: string) => void;
  ask: () => void;
  children?: React.ReactNode;
}) {
  return (
    <div className="filter-row">
      <div className="filter-bar">
        <ListFilter aria-hidden="true" size={15} />
        {value && (
          <button
            type="button"
            className="filter-chip"
            aria-label={`Remove filter ${value}`}
            onClick={() => onChange("")}
          >
            {value} ×
          </button>
        )}
        <input
          key={value}
          type="search"
          aria-label="Filter items"
          placeholder="Add Filter"
          list="filters"
          onKeyDown={(event) => {
            if (event.key === "Enter")
              onChange([value, event.currentTarget.value.trim()].filter(Boolean).join(" "));
          }}
        />
        <datalist id="filters">
          {[
            "status:open",
            "status:todo",
            'status:"In Progress"',
            "status:done",
            "priority:high",
            "due:overdue",
            "project:",
            "goal:",
            "label:",
          ].map((option) => (
            <option key={option} value={option} />
          ))}
        </datalist>
        <button
          type="button"
          className="icon-button accent"
          aria-label="Write filter with AI"
          onClick={ask}
        >
          <Sparkles size={15} />
        </button>
      </div>
      {children}
    </div>
  );
}
