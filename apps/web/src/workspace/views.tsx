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
import { TimelineLinks } from "@web/workspace/timeline-links";
import { ArrowDownRight, ChevronDown, ChevronLeft, ChevronRight, Plus } from "lucide-react";
import { type CSSProperties, type DragEventHandler, useRef, useState } from "react";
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

function sortTasks(tasks: Task[], sort: View["sort"]) {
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

function TaskCard({
  task,
  tasks,
  open,
  drag,
  endDrag,
}: {
  task: Task;
  tasks: Task[];
  open: (task: Task) => void;
  drag?: DragEventHandler<HTMLButtonElement>;
  endDrag?: () => void;
}) {
  return (
    <button
      type="button"
      className="task-card"
      draggable={Boolean(drag)}
      onDragStart={drag}
      onDragEnd={endDrag}
      onClick={() => open(task)}
    >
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

function BoardColumns({
  columns,
}: {
  columns: { title: string; count: number; body: React.ReactNode }[];
}) {
  const board = useRef<HTMLDivElement>(null);
  function scroll(direction: number) {
    board.current?.scrollBy({ left: direction * board.current.clientWidth });
  }
  return (
    <>
      <div className="board-arrows">
        <button
          type="button"
          className="icon-button"
          aria-label="Previous column"
          onClick={() => scroll(-1)}
        >
          <ChevronLeft size={18} />
        </button>
        <button
          type="button"
          className="icon-button"
          aria-label="Next column"
          onClick={() => scroll(1)}
        >
          <ChevronRight size={18} />
        </button>
      </div>
      <div className="board" ref={board}>
        {columns.map((column) => (
          <section key={column.title} className="board-column" aria-label={column.title}>
            <h2>
              {column.title} <span className="count">{column.count}</span>
            </h2>
            {column.body}
          </section>
        ))}
      </div>
    </>
  );
}

export function Board({ data, tasks, view, project, open, edit, add }: TaskProps) {
  const [moving, setMoving] = useState<string>();
  return (
    <BoardColumns
      columns={statuses.map((status) => {
        const items = sortTasks(
          tasks.filter((task) => task.status === status),
          view.sort
        );
        return {
          title: status,
          count: items.length,
          body: (
            <>
              {status === "In Progress" && items.length > 3 && (
                <p className="risk wip">Over the work-in-progress limit of 3.</p>
              )}
              <fieldset
                className="board-stack"
                aria-label={`${status} tasks`}
                onDragOver={(event) => {
                  if (moving) event.preventDefault();
                }}
                onDrop={(event) => {
                  event.preventDefault();
                  const task = tasks.find((item) => item.id === moving);
                  if (task && task.status !== status) edit({ ...task, status });
                  setMoving(undefined);
                }}
              >
                {items.map((task) => (
                  <TaskCard
                    key={task.id}
                    task={task}
                    tasks={data.tasks}
                    open={open}
                    drag={(event) => {
                      event.dataTransfer.effectAllowed = "move";
                      event.dataTransfer.setData("text/plain", task.id);
                      setMoving(task.id);
                    }}
                    endDrag={() => setMoving(undefined)}
                  />
                ))}
                <button type="button" className="add-row" onClick={() => add(project, status)}>
                  <Plus size={14} /> Add Card
                </button>
              </fieldset>
            </>
          ),
        };
      })}
    />
  );
}

export function ProjectCard({ project, data }: { project: Project; data: Workspace }) {
  const goal = data.goals.find((item) => item.id === project.goal);
  const tasks = data.tasks.filter((task) => task.project === project.id);
  const risk = tasks.some((task) => task.status !== "Done" && task.due && task.due < today);
  return (
    <Link to={projectUrl(project.id, project.views[0].id)} className="project-card">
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

export function ProjectBoard({
  projects,
  data,
  add,
}: {
  projects: Project[];
  data: Workspace;
  add: () => void;
}) {
  return (
    <BoardColumns
      columns={statuses.map((status) => {
        const items = projects.filter((item) => item.status === status);
        return {
          title: status === "Todo" ? "Icebox" : status,
          count: items.length,
          body: (
            <>
              {items.map((project) => (
                <ProjectCard key={project.id} project={project} data={data} />
              ))}
              <button type="button" className="add-row" onClick={add}>
                <Plus size={14} /> Add Project
              </button>
            </>
          ),
        };
      })}
    />
  );
}

const scales = { Day: 1, Week: 7, Month: 31, Quarter: 92, Year: 365 };
const dayMs = 86_400_000;

function time(date: string) {
  return Date.parse(`${date}T00:00:00Z`);
}

export function Roadmap({ tasks, data, open }: Pick<TaskProps, "tasks" | "data" | "open">) {
  const [scale, setScale] = useState<keyof typeof scales>("Week");
  const [offset, setOffset] = useState(0);
  const range = scales[scale] * 6;
  const origin = time(today) + (offset - 2) * scales[scale] * dayMs;
  const position = (date: string) => (time(date) - origin) / (range * dayMs);
  const dated = tasks.filter((task) => task.start || task.due);
  const undated = tasks.filter((task) => !task.start && !task.due);
  const todayPosition = position(today);
  return (
    <div className="roadmap">
      <div className="timeline-tools">
        <fieldset className="segmented" aria-label="Roadmap scale">
          {(Object.keys(scales) as (keyof typeof scales)[]).map((entry) => (
            <button
              type="button"
              key={entry}
              aria-pressed={scale === entry}
              onClick={() => {
                setScale(entry);
                setOffset(0);
              }}
            >
              {entry}
            </button>
          ))}
        </fieldset>
        <button
          type="button"
          className="icon-button"
          aria-label="Earlier dates"
          onClick={() => setOffset(offset - 1)}
        >
          <ChevronLeft size={16} />
        </button>
        <button type="button" className="control" onClick={() => setOffset(0)}>
          Today
        </button>
        <button
          type="button"
          className="icon-button"
          aria-label="Later dates"
          onClick={() => setOffset(offset + 1)}
        >
          <ChevronRight size={16} />
        </button>
      </div>
      <div className="timeline-scroll">
        <div className="timeline">
          <div className="timeline-row timeline-caption">
            <strong>Project and Task</strong>
            <div className="timeline-dates">
              {Array.from({ length: 6 }, (_, index) =>
                formatDate(
                  new Date(origin + index * scales[scale] * dayMs).toISOString().slice(0, 10)
                )
              ).map((date) => (
                <span key={date}>{date}</span>
              ))}
            </div>
          </div>
          <div className="timeline-body">
            <TimelineLinks tasks={dated} position={position} range={range} />
            {dated.map((task) => {
              const start = position(task.start || task.due);
              const end = position(task.due || task.start) + 1 / range;
              const inRange = end > 0 && start < 1;
              const deps = task.dependencies
                .map((id) => data.tasks.find((item) => item.id === id)?.title)
                .filter(Boolean);
              return (
                <div className="timeline-row" key={task.id}>
                  <button type="button" className="task-name" onClick={() => open(task)}>
                    {task.title}
                  </button>
                  <div className="timeline-track">
                    {todayPosition >= 0 && todayPosition < 1 && (
                      <span className="today-line" style={{ left: `${todayPosition * 100}%` }} />
                    )}
                    {inRange && (
                      <button
                        type="button"
                        className="timeline-bar"
                        data-done={task.status === "Done"}
                        style={{
                          left: `${Math.max(0, start) * 100}%`,
                          width: `${Math.max(1, (Math.min(1, end) - Math.max(0, start)) * 100)}%`,
                        }}
                        aria-label={`Edit dates for ${task.title}, ${formatDate(task.start || task.due)} to ${formatDate(task.due || task.start)}${deps.length ? `, depends on ${deps.join(", ")}` : ""}`}
                        onClick={() => open(task)}
                      >
                        {deps.length > 0 && <ArrowDownRight size={13} />}
                      </button>
                    )}
                  </div>
                </div>
              );
            })}
          </div>
        </div>
      </div>
      {undated.length > 0 && (
        <div className="undated">
          <strong>Without Dates</strong>
          {undated.map((task) => (
            <button type="button" className="control" key={task.id} onClick={() => open(task)}>
              {task.title}
            </button>
          ))}
        </div>
      )}
    </div>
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
