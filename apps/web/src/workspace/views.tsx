import { Progress, StatusPill, TaskField } from "@web/workspace/controls";
import {
  formatDate,
  type Project,
  priorities,
  statuses,
  type Task,
  taskCounts,
  today,
  type View,
  type Workspace,
} from "@web/workspace/model";
import { projectUrl } from "@web/workspace/navigation";
import type { DragHandlers } from "@web/workspace/pointer-drag";
import { ChevronDown, Plus } from "lucide-react";
import type { CSSProperties } from "react";
import { Link } from "react-router-dom";

type TaskProps = {
  data: Workspace;
  tasks: Task[];
  view: View;
  open: (task: Task) => void;
  edit: (task: Task) => void;
  add: (project?: string, status?: Task["status"]) => void;
  project?: string;
};

export function blocked(task: Task, tasks: Task[]) {
  return (
    task.status !== "Done" &&
    task.dependencies.some((id) =>
      tasks.some((entry) => entry.id === id && entry.status !== "Done")
    )
  );
}

function taskGroups({
  data,
  tasks,
  view,
  project,
}: TaskProps): { title: string; items: Task[]; project?: string; status?: Task["status"] }[] {
  const group = project ? view.group : "Project";
  switch (group) {
    case "Project":
      return [...new Set(tasks.map((task) => task.project))].map((id) => ({
        title: data.projects.find((item) => item.id === id)?.title ?? "Project",
        items: tasks.filter((task) => task.project === id),
        project: id,
      }));
    case "Status":
      return [statuses[1], statuses[0], statuses[2]].map((status) => ({
        title: status,
        items: tasks.filter((task) => task.status === status),
        status,
        project,
      }));
    case "Priority":
      return [...priorities].reverse().map((priority) => ({
        title: priority,
        items: tasks.filter((task) => task.priority === priority),
        project,
      }));
    case "None":
      return [{ title: "Tasks", items: tasks, project }];
  }
}

export function sortTasks(tasks: Task[], sort: View["sort"]) {
  if (sort === "Due")
    return [...tasks].sort((a, b) => (a.due || "9999").localeCompare(b.due || "9999"));
  if (sort === "Title") return [...tasks].sort((a, b) => a.title.localeCompare(b.title));
  return tasks;
}

export function Table(props: TaskProps) {
  const { data, tasks, view, open, edit, add, project } = props;
  if (!tasks.length)
    return <Empty label="No tasks to show" action="Add Task" add={() => add(project)} />;
  return (
    <div className="table-groups">
      {taskGroups(props)
        .filter((group) => group.items.length > 0)
        .map((group) => (
          <details className="table-group" open key={group.title}>
            <summary>
              <ChevronDown size={14} /> <strong>{group.title}</strong>{" "}
              <span className="count">{group.items.length}</span>
              {view.sums && (
                <small>Estimate {group.items.reduce((sum, task) => sum + task.estimate, 0)}</small>
              )}
            </summary>
            <div className="table-scroll">
              <table>
                <thead>
                  <tr>
                    <th scope="col">Title</th>
                    <th scope="col">Status</th>
                    {view.columns.map((field) => (
                      <th scope="col" key={field}>
                        {field}
                      </th>
                    ))}
                  </tr>
                </thead>
                <tbody>
                  {sortTasks(group.items, view.sort).map((task) => (
                    <tr key={task.id}>
                      <td>
                        <span className="task-cell">
                          <input
                            type="checkbox"
                            checked={task.status === "Done"}
                            aria-label={`Mark ${task.title} ${task.status === "Done" ? "todo" : "done"}`}
                            onChange={() =>
                              edit({ ...task, status: task.status === "Done" ? "Todo" : "Done" })
                            }
                          />
                          <button className="task-name" type="button" onClick={() => open(task)}>
                            {task.title}
                          </button>
                          {task.subtasks.length > 0 && (
                            <small>
                              {task.subtasks.filter((item) => item.done).length}/
                              {task.subtasks.length}
                            </small>
                          )}
                        </span>
                      </td>
                      <td>
                        <StatusPill status={task.status} blocked={blocked(task, data.tasks)} />
                      </td>
                      {view.columns.map((field) => (
                        <td key={field}>
                          <TaskField field={field} task={task} edit={edit} />
                        </td>
                      ))}
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
            <div className="mobile-cards">
              {sortTasks(group.items, view.sort).map((task) => (
                <TaskCard key={task.id} task={task} tasks={data.tasks} open={open} />
              ))}
            </div>
            <button
              type="button"
              className="add-row"
              onClick={() => add(group.project, group.status)}
            >
              <Plus size={14} /> Add Task
            </button>
          </details>
        ))}
    </div>
  );
}

export function TaskCard({
  task,
  tasks,
  open,
  drag,
}: {
  task: Task;
  tasks: Task[];
  open: (task: Task) => void;
  drag?: DragHandlers;
}) {
  return (
    <button type="button" className="task-card" {...drag} onClick={() => open(task)}>
      <strong>{task.title}</strong>
      <span className="card-meta">
        <StatusPill status={task.status} blocked={blocked(task, tasks)} />
        {task.due && <span>{formatDate(task.due)}</span>}
        {task.estimate > 0 && (
          <span>
            {task.estimate} pt{task.estimate === 1 ? "" : "s"}
          </span>
        )}
      </span>
      {task.subtasks.length > 0 && (
        <Progress
          done={task.subtasks.filter((item) => item.done).length}
          total={task.subtasks.length}
        />
      )}
      {task.labels.length > 0 && (
        <span className="label-row">
          {[...new Set(task.labels)].map((label) => (
            <span className="tag" key={label}>
              {label}
            </span>
          ))}
        </span>
      )}
    </button>
  );
}

export function ProjectCard({
  project,
  data,
  drag,
}: {
  project: Project;
  data: Workspace;
  drag?: DragHandlers;
}) {
  const goal = data.goals.find((item) => item.id === project.goal);
  const tasks = data.tasks.filter((task) => task.project === project.id);
  const risk = tasks.some((task) => task.status !== "Done" && task.due && task.due < today);
  return (
    <Link
      to={projectUrl(project.id, project.views[0].id)}
      className="project-card"
      draggable={false}
      {...drag}
    >
      <span className="card-title">
        <strong>{project.title}</strong>
        {risk && <span className="risk">At Risk</span>}
      </span>
      {project.description && <small>{project.description}</small>}
      <Progress {...taskCounts(tasks)} />
      <small className="project-mark" style={{ "--project-color": goal?.color } as CSSProperties}>
        {goal?.title}
      </small>
    </Link>
  );
}

export function Empty({ label, action, add }: { label: string; action: string; add: () => void }) {
  return (
    <div className="empty">
      <strong>{label}</strong>
      <button type="button" className="control" onClick={add}>
        <Plus size={15} /> {action}
      </button>
    </div>
  );
}
