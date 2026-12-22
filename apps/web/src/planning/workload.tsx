import type { MemberDto, ProjectDto, TaskDto } from "@milestones/contracts";
import { taskStatus } from "@web/planning/lists";
import { memberNames, unassigned } from "@web/planning/people";
import { StatusPill } from "@web/workspace/controls";
import { formatDate, today } from "@web/workspace/model";
import { taskUrl } from "@web/workspace/navigation";
import type { CSSProperties } from "react";
import { Link } from "react-router-dom";

const day = 86_400_000;
const recentDays = 14;
const nextLimit = 5;
const now = Date.parse(today);
const isoDate = (time: number) => new Date(time).toISOString().slice(0, 10);

/** This week and the next ones, each up to its Sunday. */
const weekEnds = [0, 1, 2, 3].map(
  (week) => now + (((7 - new Date(now).getUTCDay()) % 7) + week * 7) * day
);
const columns = [
  "This Week",
  ...weekEnds.slice(0, -1).map((end) => `From ${formatDate(isoDate(end + day))}`),
  "Later",
  "No Dates",
];
const later = weekEnds.length;
const noDates = later + 1;

type Person = { id: string; name: string };
type Load = { points: number[]; open: number; withoutEstimate: number };

function columnOf(time: number) {
  const week = weekEnds.findIndex((end) => time <= end);
  return week < 0 ? later : week;
}

/** Spreads an estimate evenly over the days left. Overdue work counts for this week. */
function spread({ start, end }: TaskDto, estimate: number) {
  const points = columns.map(() => 0);
  const last = end ?? start;
  if (!last) {
    points[noDates] = estimate;
    return points;
  }
  const until = Math.max(now, Date.parse(last));
  const from = Math.min(until, Math.max(now, Date.parse(start ?? last)));
  const days = (until - from) / day + 1;
  for (let time = from; time <= until && columnOf(time) < later; time += day)
    points[columnOf(time)] += estimate / days;
  points[later] = Math.max(0, estimate - points.reduce((sum, value) => sum + value, 0));
  return points;
}

/** The estimate that counts for a task. That of a parent already covers its subtasks. */
function countedEstimate(task: TaskDto, parent?: TaskDto) {
  return parent && parent.estimate !== null ? 0 : task.estimate;
}

/** The open work of each person. A subtask nobody has belongs to whoever has its task. */
function loads(tasks: TaskDto[]) {
  const byId = new Map(tasks.map((task) => [task.id, task]));
  const result = new Map<string, Load>();
  for (const task of tasks.filter(({ status }) => status !== "done")) {
    const parent = byId.get(task.parentTaskId ?? "");
    const assigned = task.assignees.length ? task : (parent ?? task);
    const people = assigned.assignees.length ? assigned.assignees : [unassigned];
    const estimate = countedEstimate(task, parent);
    const points = spread(task, (estimate ?? 0) / people.length);
    for (const id of people) {
      const load = result.get(id);
      result.set(id, {
        points: points.map((value, index) => value + (load?.points[index] ?? 0)),
        open: (load?.open ?? 0) + 1,
        withoutEstimate: (load?.withoutEstimate ?? 0) + (estimate === null ? 1 : 0),
      });
    }
  }
  return result;
}

/** What someone works on. Unassigned work leaves out subtasks, which follow their task. */
function workOf(tasks: TaskDto[], person: string) {
  const own = tasks.filter(({ assignees, parentTaskId }) =>
    person === unassigned ? !assignees.length && parentTaskId === null : assignees.includes(person)
  );
  const due = ({ end }: TaskDto) => end ?? "9999";
  const open = own
    .filter(({ status }) => status !== "done")
    .sort((left, right) => due(left).localeCompare(due(right)));
  const overdue = open.filter(({ end }) => end && end < today);
  const onTime = open.filter((task) => !overdue.includes(task));
  const since = isoDate(now - recentDays * day);
  return {
    Overdue: overdue,
    "In Progress": onTime.filter(({ status }) => status === "inProgress"),
    "Up Next": onTime.filter(({ status }) => status !== "inProgress"),
    "Recently Done": own
      .filter(({ status, updatedAt }) => status === "done" && updatedAt >= since)
      .sort((left, right) => right.updatedAt.localeCompare(left.updatedAt)),
  };
}

/** What each person is working on and how much is planned for them. */
export function Workload({
  tasks,
  projects,
  members,
  person,
}: {
  tasks: TaskDto[];
  projects: ProjectDto[];
  members?: MemberDto[];
  /** Shows only this person when set. */
  person: string;
}) {
  const everyone: Person[] = [
    ...[...memberNames(members)].map(([id, name]) => ({ id, name })),
    { id: unassigned, name: "Unassigned" },
  ];
  const people = everyone.filter(({ id }) => !person || id === person);
  const titles = new Map(projects.map(({ id, title }) => [id, title]));
  return (
    <div className="workload">
      <LoadTable people={people} loads={loads(tasks)} />
      <div className="workload-people">
        {people.map(({ id, name }) => (
          <PersonWork key={id} name={name} work={workOf(tasks, id)} projects={titles} />
        ))}
      </div>
    </div>
  );
}

function LoadTable({ people, loads }: { people: Person[]; loads: ReadonlyMap<string, Load> }) {
  const most = Math.max(...[...loads.values()].flatMap(({ points }) => points));
  const number = new Intl.NumberFormat("en-GB", { maximumFractionDigits: 1 });
  const uncounted = people.some(({ id }) => loads.get(id)?.withoutEstimate);
  return (
    <section aria-labelledby="planned-work">
      <h2 id="planned-work">Planned Work</h2>
      <p className="workload-note">
        Estimates of open tasks, spread over the days they have left.
        {uncounted && " Tasks without an estimate are only counted under Open."}
      </p>
      {/* biome-ignore lint/a11y/noNoninteractiveTabindex: a narrow screen scrolls the table */}
      <section className="workload-scroll" aria-label="Planned work by week" tabIndex={0}>
        <table className="workload-table">
          <thead>
            <tr>
              <th scope="col">Person</th>
              <th scope="col">Open</th>
              {columns.map((column) => (
                <th scope="col" key={column}>
                  {column}
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {people.map(({ id, name }) => {
              const load = loads.get(id);
              return (
                <tr key={id}>
                  <th scope="row" dir="auto">
                    {name}
                  </th>
                  <td>{load?.open ?? 0}</td>
                  {columns.map((column, index) => {
                    const points = load?.points[index] ?? 0;
                    return (
                      <td
                        key={column}
                        className="workload-cell"
                        style={{ "--load": most ? points / most : 0 } as CSSProperties}
                      >
                        {number.format(points)}
                      </td>
                    );
                  })}
                </tr>
              );
            })}
          </tbody>
        </table>
      </section>
    </section>
  );
}

function PersonWork({
  name,
  work,
  projects,
}: {
  name: string;
  work: ReturnType<typeof workOf>;
  projects: ReadonlyMap<string, string>;
}) {
  const groups = Object.entries(work).filter(([, tasks]) => tasks.length);
  return (
    <section aria-label={name}>
      <h2 dir="auto">{name}</h2>
      {!groups.length && <p className="empty">No tasks</p>}
      {groups.map(([label, tasks]) => {
        const shown = label === "Up Next" ? tasks.slice(0, nextLimit) : tasks;
        return (
          <div key={label}>
            <h3>
              {label} <span className="count">{tasks.length}</span>
            </h3>
            <ul aria-label={label}>
              {shown.map((task) => (
                <li key={task.id}>
                  <span>
                    <Link to={taskUrl(task.id)} dir="auto">
                      {task.title}
                    </Link>
                    <small dir="auto">
                      {projects.get(task.projectId)}
                      {task.end && `, due ${formatDate(task.end)}`}
                    </small>
                  </span>
                  <StatusPill status={taskStatus[task.status]} />
                </li>
              ))}
            </ul>
            {shown.length < tasks.length && <small>{tasks.length - shown.length} more</small>}
          </div>
        );
      })}
    </section>
  );
}
