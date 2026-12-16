import { z } from "zod";

export const statuses = ["Todo", "In Progress", "Done"] as const;
export const priorities = ["Low", "Medium", "High", "Urgent"] as const;
export const layouts = ["Table", "Board", "Roadmap"] as const;
export const colors = ["#0f766e", "#4338ca", "#a21caf", "#b45309"] as const;
export const fields = ["Priority", "Due", "Estimate", "Iteration", "Labels"] as const;
export const maxTrackedMinutes = 0xffff_ffff;

const title = z.string().trim().min(1).max(160);
const date = z.iso.date();
const goal = z.object({ id: z.string(), title, description: z.string(), color: z.enum(colors) });
const view = z.object({
  id: z.string(),
  title,
  layout: z.enum(layouts),
  filter: z.string(),
  group: z.enum(["Status", "Project", "Priority", "None"]),
  sort: z.enum(["Default", "Due", "Title"]),
  columns: z.array(z.enum(fields)),
  slice: z.boolean(),
  sums: z.boolean(),
});
const project = z.object({
  id: z.string(),
  goal: z.string(),
  title,
  description: z.string(),
  status: z.enum(statuses),
  views: z.array(view).min(1),
});
const task = z.object({
  id: z.string(),
  project: z.string(),
  title,
  status: z.enum(statuses),
  priority: z.enum(priorities),
  start: date.or(z.literal("")),
  due: date.or(z.literal("")),
  estimate: z.number().min(0),
  trackedMinutes: z.number().int().min(0).max(maxTrackedMinutes).optional(),
  iteration: z.string(),
  labels: z.array(z.string()),
  description: z.string(),
  subtasks: z.array(z.object({ id: z.string(), title, done: z.boolean() })),
  dependencies: z.array(z.string()),
  attachments: z.array(
    z.object({
      id: z.string(),
      name: z.string(),
      data: z.string().regex(/^data:image\/(png|jpeg|webp|gif);base64,[A-Za-z0-9+/=]+$/),
    })
  ),
  activity: z.array(z.object({ id: z.string(), text: z.string() })),
});

export const ranges = ["This Week", "This Month", "All Dates"] as const;
export const sections = ["Goals", "Tasks Due", "Projects"] as const;
const section = z.enum(sections);
export const workspace = z.object({
  goals: z.array(goal),
  projects: z.array(project),
  tasks: z.array(task),
  home: z.array(section),
  ranges: z.record(section, z.enum(ranges)),
  density: z.enum(["Compact", "Comfortable"]),
  theme: z.enum(["System", "Light", "Dark", "High Contrast"]),
});
export type Workspace = z.infer<typeof workspace>;
export type Goal = z.infer<typeof goal>;
export type Project = z.infer<typeof project>;
export type Task = z.infer<typeof task>;
export type View = z.infer<typeof view>;
export type Status = Task["status"];
export type Layout = View["layout"];

export function canMoveProject(project: Project, status: Status) {
  return status === project.status || (status !== "Done" && project.status !== "Done");
}

export function updateProjectStatuses(data: Workspace): Workspace {
  const completion = new Map<string, boolean>();
  for (const task of data.tasks) {
    completion.set(task.project, task.status === "Done" && completion.get(task.project) !== false);
  }
  const projects = data.projects.map((project): Project => {
    const complete = completion.get(project.id);
    if (complete === true)
      return project.status === "Done" ? project : { ...project, status: "Done" };
    if (project.status !== "Done") return project;
    return { ...project, status: complete === undefined ? "Todo" : "In Progress" };
  });
  return { ...data, projects };
}

export function makeView(layout: Layout, id: string = crypto.randomUUID(), name?: string): View {
  return {
    id,
    title: name ?? layout,
    layout,
    filter: "",
    group: "Status",
    sort: "Default",
    columns: [...fields],
    slice: false,
    sums: false,
  };
}

export function makeTask(project: string, title: string): Task {
  return {
    id: crypto.randomUUID(),
    project,
    title,
    status: "Todo",
    priority: "Medium",
    start: "",
    due: "",
    estimate: 0,
    iteration: "",
    labels: [],
    description: "",
    subtasks: [],
    dependencies: [],
    attachments: [],
    activity: [{ id: crypto.randomUUID(), text: "Task created" }],
  };
}

export function formatDate(date: string) {
  return date
    ? new Intl.DateTimeFormat("en-GB", { day: "numeric", month: "short", timeZone: "UTC" }).format(
        new Date(date)
      )
    : "—";
}

export function taskCounts(tasks: Task[]) {
  return { done: tasks.filter((task) => task.status === "Done").length, total: tasks.length };
}

export const today = new Intl.DateTimeFormat("sv-SE", {
  year: "numeric",
  month: "2-digit",
  day: "2-digit",
}).format(new Date());
