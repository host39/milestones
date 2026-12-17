import type { GoalDto, ProjectDto, TaskDto } from "@milestones/contracts";
import { expect, test } from "@playwright/test";
import {
  createGoal,
  createProject,
  createTask,
  listGoals,
  listPlanningTasks,
  listProjects,
  listTasks,
  PlanningDataError,
  PlanningProjectArchivedError,
  patchTask,
} from "@web/api/planning";

const revision = "9007199254740993";
const etag = `"${revision}"`;
const date = "2026-03-25T00:00:00Z";
const record = { revision, createdAt: date, updatedAt: date };
const presentation = { description: "", icon: "", color: null };
const goal: GoalDto = {
  ...record,
  ...presentation,
  id: "01994860-38b2-7123-8316-78234be12231",
  order: 0,
  title: "Goal",
};
const project: ProjectDto = {
  ...record,
  ...presentation,
  id: "01994860-38b2-7123-8316-78234be12232",
  goalId: goal.id,
  readme: "",
  start: null,
  end: null,
  archived: false,
  status: "open",
  title: "Project",
};
const task: TaskDto = {
  ...record,
  id: "01994860-38b2-7123-8316-78234be12233",
  projectId: project.id,
  parentTaskId: null,
  title: "Task",
  description: "",
  estimate: null,
  trackedMinutes: null,
  priority: "medium",
  order: 0,
  start: null,
  end: null,
  status: "todo",
};
const projectUrl = `/web/api/v1/projects/${project.id}`;
const page = { limit: 20, offset: 40 };
const query = "?limit=20&offset=40";

type Exchange = {
  url: string;
  response: Response;
  method?: "PATCH";
  body?: object;
  ifMatch?: string;
};

const originalFetch = globalThis.fetch;

test.afterEach(() => {
  globalThis.fetch = originalFetch;
});

function expectFetch(...exchanges: Exchange[]) {
  globalThis.fetch = async (url, init) => {
    const next = exchanges.shift();
    if (!next) throw new Error("Unexpected fetch");
    expect(url).toBe(next.url);
    expect(init).toMatchObject({
      method: next.method ?? (next.body ? "POST" : "GET"),
      cache: "no-store",
      credentials: "same-origin",
      mode: "same-origin",
      redirect: "error",
    });
    expect(init?.body).toBe(JSON.stringify(next.body));
    const headers = new Headers(init?.headers);
    expect(headers.get("X-Request-Id")).toMatch(/^[0-9a-f-]{36}$/);
    expect(headers.has("Authorization")).toBe(false);
    expect(headers.has("Cookie")).toBe(false);
    expect(headers.get("Content-Type")).toBe(next.body ? "application/json" : null);
    expect(headers.get("X-Milestones-CSRF")).toBe(next.body ? "1" : null);
    expect(headers.get("If-Match")).toBe(next.ifMatch ?? null);
    return next.response;
  };
  return () => expect(exchanges).toHaveLength(0);
}

test("lists goals, projects and tasks with explicit pagination", async () => {
  const goalPage = { items: [goal], total: 41 };
  const projectPage = { items: [project], total: 41 };
  const taskPage = { items: [task], total: 41 };
  const complete = expectFetch(
    { url: `/web/api/v1/goals${query}`, response: Response.json(goalPage) },
    {
      url: `/web/api/v1/projects${query}&archived=false`,
      response: Response.json(projectPage),
    },
    { url: `${projectUrl}/tasks${query}`, response: Response.json(taskPage) }
  );

  expect(await listGoals(page)).toEqual(goalPage);
  expect(await listProjects({ ...page, archived: false })).toEqual(projectPage);
  expect(await listTasks(project.id, page)).toEqual(taskPage);
  complete();
});

test("sends one aggregate task request for both selectors and decodes subtasks", async () => {
  const child = { ...task, id: "01994860-38b2-7123-8316-78234be12234", parentTaskId: task.id };
  const response = { items: [task, child], total: 43 };
  const done = expectFetch({
    url: `/web/api/v1/planning/tasks${query}&goalIds=${goal.id}&projectIds=${project.id}`,
    response: Response.json(response),
  });
  const selection = { goalIds: [goal.id], projectIds: [project.id] };
  expect(await listPlanningTasks(selection, page)).toEqual(response);
  await expect(
    listPlanningTasks({ ...selection, goalIds: [goal.id, goal.id] }, page)
  ).rejects.toBeInstanceOf(PlanningDataError);
  await expect(listPlanningTasks({ goalIds: [], projectIds: [] }, page)).rejects.toBeInstanceOf(
    PlanningDataError
  );
  done();
});

test("lists projects for multiple goals in the default active scope", async () => {
  const secondGoal = "01994860-38b2-7123-8316-78234be12235";
  const item = { ...project, goalId: secondGoal };
  const response = { items: [item], total: 41 };
  const done = expectFetch({
    url: `/web/api/v1/projects${query}&goalIds=${goal.id}%2C${secondGoal}`,
    response: Response.json(response),
  });
  expect(await listProjects({ ...page, goalIds: [goal.id, secondGoal] })).toEqual(response);
  await expect(listProjects({ ...page, goalIds: [secondGoal, secondGoal] })).rejects.toBeInstanceOf(
    PlanningDataError
  );
  done();
});

test("creates records and sends the current strong project ETag when creating a task", async () => {
  const goalInput = { title: goal.title };
  const projectInput = { title: project.title, goalId: goal.id };
  const taskInput = { title: task.title };
  const complete = expectFetch(
    {
      url: "/web/api/v1/goals",
      body: goalInput,
      response: Response.json({ data: goal }, { status: 201 }),
    },
    {
      url: "/web/api/v1/projects",
      body: projectInput,
      response: Response.json({ data: project }, { status: 201 }),
    },
    {
      url: projectUrl,
      response: Response.json({ data: project }, { headers: { ETag: etag } }),
    },
    {
      url: `${projectUrl}/tasks`,
      body: taskInput,
      ifMatch: etag,
      response: Response.json({ data: task }, { status: 201 }),
    }
  );

  expect(await createGoal(goalInput)).toEqual(goal);
  expect(await createProject(projectInput)).toEqual(project);
  expect(await createTask(project.id, taskInput)).toEqual(task);
  complete();
});

test("preserves HTTP failures and surfaces a stale revision without retrying", async () => {
  const body = { title: task.title };
  const error = { error: "The project changed.", code: "STALE_REVISION" };
  const requestId = "00000000-0000-4000-8000-000000000001";
  const complete = expectFetch(
    { url: `/web/api/v1/goals${query}`, response: new Response(null, { status: 401 }) },
    { url: `/web/api/v1/projects${query}`, response: new Response(null, { status: 403 }) },
    {
      url: projectUrl,
      response: Response.json({ data: project }, { headers: { ETag: etag } }),
    },
    {
      url: `${projectUrl}/tasks`,
      body,
      ifMatch: etag,
      response: Response.json(error, { status: 412, headers: { "X-Request-Id": requestId } }),
    }
  );

  await expect(listGoals(page)).rejects.toMatchObject({ name: "ApiError", status: 401 });
  await expect(listProjects(page)).rejects.toMatchObject({ name: "ApiError", status: 403 });
  await expect(createTask(project.id, body)).rejects.toMatchObject({
    name: "ApiError",
    status: 412,
    code: error.code,
    message: error.error,
    requestId,
  });
  complete();
});

test("skips task creation if the current project is archived", async () => {
  const complete = expectFetch({
    url: projectUrl,
    response: Response.json({ data: { ...project, archived: true } }, { headers: { ETag: etag } }),
  });

  await expect(createTask(project.id, { title: task.title })).rejects.toThrow(
    PlanningProjectArchivedError
  );
  complete();
});

test("rejects malformed JSON, invalid records, and mismatched project ETags", async () => {
  const complete = expectFetch(
    { url: `/web/api/v1/goals${query}`, response: new Response("<html>Wrong endpoint</html>") },
    {
      url: `/web/api/v1/projects${query}`,
      response: Response.json({ items: [{ ...project, revision: Number(revision) }], total: 1 }),
    },
    {
      url: projectUrl,
      response: Response.json({ data: project }, { headers: { ETag: '"1"' } }),
    }
  );

  await expect(listGoals(page)).rejects.toThrow(PlanningDataError);
  await expect(listProjects(page)).rejects.toThrow(PlanningDataError);
  await expect(createTask(project.id, { title: task.title })).rejects.toThrow(PlanningDataError);
  await expect(listTasks("../goals", page)).rejects.toThrow();
  await expect(createGoal({ title: "" })).rejects.toThrow();
  complete();
});

test("patches task status and dates using the current task revision", async () => {
  const original = { ...task, end: "2026-04-18" };
  const done: TaskDto = { ...original, status: "done", revision: "9007199254740994" };
  const dates = { start: "2026-04-17", end: null };
  const updated: TaskDto = { ...done, ...dates, revision: "9007199254740995" };
  const url = `${projectUrl}/tasks/${task.id}`;
  const complete = expectFetch(
    {
      url,
      method: "PATCH",
      body: { status: "done" },
      ifMatch: etag,
      response: Response.json({ data: done }),
    },
    {
      url,
      method: "PATCH",
      body: dates,
      ifMatch: `"${done.revision}"`,
      response: Response.json({ data: updated }),
    }
  );

  const result = await patchTask(original, { status: "done" });
  expect(result).toEqual(done);
  expect(await patchTask(result, dates)).toEqual(updated);
  complete();
});

test("returns a stale task revision without reading or retrying", async () => {
  const body = { end: null };
  const complete = expectFetch({
    url: `${projectUrl}/tasks/${task.id}`,
    method: "PATCH",
    body,
    ifMatch: etag,
    response: Response.json(
      { error: "The task changed.", code: "STALE_REVISION" },
      { status: 412 }
    ),
  });

  await expect(patchTask(task, body)).rejects.toMatchObject({
    name: "ApiError",
    status: 412,
    code: "STALE_REVISION",
  });
  complete();
});

test("rejects invalid task patch inputs before fetching", async () => {
  const complete = expectFetch();

  await expect(patchTask(task, {})).rejects.toMatchObject({ name: "ZodError" });
  await expect(patchTask(task, { start: "2026-04-20", end: "2026-04-19" })).rejects.toMatchObject({
    name: "ZodError",
  });
  await expect(patchTask({ ...task, id: ".." }, { status: "done" })).rejects.toMatchObject({
    name: "ZodError",
  });
  await expect(
    patchTask({ ...task, revision: "9223372036854775808" }, { status: "done" })
  ).rejects.toMatchObject({ name: "ZodError" });
  complete();
});

test("forwards cancellation to fetch and rejects with the abort reason", async () => {
  globalThis.fetch = async (_url, init) => {
    const signal = init?.signal;
    if (!signal) throw new Error("Missing abort signal");
    return new Promise((_resolve, reject) => {
      signal.addEventListener("abort", () => reject(signal.reason), { once: true });
    });
  };

  for (const request of [
    (signal: AbortSignal) => listGoals(page, signal),
    (signal: AbortSignal) => patchTask(task, { status: "done" }, signal),
  ]) {
    const controller = new AbortController();
    const pending = request(controller.signal);
    controller.abort();
    await expect(pending).rejects.toMatchObject({ name: "AbortError" });
  }
});
