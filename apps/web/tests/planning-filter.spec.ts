import { readFile } from "node:fs/promises";
import type { NumberStatsDto, ProjectDto, TaskDto, ViewDto } from "@milestones/contracts";
import { expect, type Page } from "@playwright/test";
import { openDisplay } from "./fixtures/screen";
import { test } from "./fixtures/test";
import { projectViews, viewIds } from "./fixtures/views";

const date = "2026-03-25T00:00:00Z";
const record = { createdAt: date, updatedAt: date, revision: "12", description: "" };
const project: ProjectDto = {
  ...record,
  id: "01994860-38b2-7123-8316-78234be12232",
  title: "Lisbon",
  icon: "",
  color: null,
  goalId: null,
  readme: "",
  start: null,
  end: null,
  status: "open",
  archived: false,
};
const task: TaskDto = {
  ...record,
  id: "01994860-38b2-7123-8316-78234be12233",
  projectId: project.id,
  parentTaskId: null,
  assignees: [],
  title: "Book train",
  start: "2026-03-23",
  end: "2026-03-25",
  estimate: null,
  trackedMinutes: null,
  order: 0,
  priority: "high",
  status: "inProgress",
};
const matching = [
  { ...task, id: "01994860-38b2-7123-8316-78234be12234", title: "Find a guide" },
  task,
];
const all = [
  ...matching,
  {
    ...task,
    id: "01994860-38b2-7123-8316-78234be12235",
    title: "Check baggage",
    status: "todo",
  },
];
const query = 'status:"In Progress" priority:high,urgent';
const invalid = "priority:high,😀";
const message = "Choose low, medium, high or urgent.";
const projectPath = `/web/api/v1/projects/${project.id}`;
const list = (items: object[], total = items.length) => ({ json: { items, total } });

function url(layout: keyof typeof viewIds, filter?: string) {
  const path = `/#/projects/${project.id}/views/${viewIds[layout]}`;
  return filter === undefined ? path : `${path}?${new URLSearchParams({ filter })}`;
}

function appliedFilter(page: Page) {
  return new URLSearchParams(new URL(page.url()).hash.split("?")[1]).get("filter");
}

async function serve(page: Page) {
  const user = {
    ...record,
    id: "01994860-38b2-7123-8316-78234be12230",
    username: "casey",
    displayName: "Casey Chen",
    role: "administrator",
    pending: false,
    disabled: false,
  };
  const server = {
    current: task,
    user,
    beforePatch: Promise.resolve(),
    archived: false,
    views: projectViews(project.id),
    writes: [] as { revision: string; body: object }[],
    denyFilter: false,
    filterRows: (items: TaskDto[]) => items,
    pages: [] as { filter: string | null; offset: number }[],
  };
  await page.route("**/web/api/auth/me", (route) => route.fulfill({ json: { data: server.user } }));
  await page.route("**/web/api/v1/goals?*", (route) => route.fulfill(list([])));
  await page.route("**/web/api/v1/projects?*", (route) => {
    const archived = new URL(route.request().url()).searchParams.get("archived") === "true";
    const items = archived === server.archived ? [{ ...project, archived }] : [];
    return route.fulfill(list(items));
  });
  await page.route(`${projectPath}/views?*`, (route) => route.fulfill(list(server.views)));
  await page.route(`${projectPath}/fields?*`, (route) => route.fulfill(list([])));
  await page.route(`${projectPath}/task-dependencies?*`, (route) => route.fulfill(list([])));
  await page.route(`${projectPath}/views/*`, async (route) => {
    const request = route.request();
    if (request.method() !== "PATCH") return route.fallback();
    const id = new URL(request.url()).pathname.split("/").at(-1);
    const current = server.views.find((view) => view.id === id);
    if (!current) return route.fulfill({ status: 404 });
    const body = request.postDataJSON();
    const revision = request.headers()["if-match"];
    server.writes.push({ revision, body });
    await server.beforePatch;
    if (revision !== `"${current.revision}"`) return route.fulfill({ status: 412 });
    const updated = {
      ...current,
      ...body,
      filter: body.filter?.trim() ?? current.filter,
      revision: String(Number(current.revision) + 1),
    };
    server.views = server.views.map((view) => (view.id === id ? updated : view));
    return route.fulfill({
      json: { data: updated },
      headers: { ETag: `"${updated.revision}"` },
    });
  });
  await page.route(new RegExp(`${projectPath}/views/[^/]+/(?:roadmap-)?tasks\\?`), (route) => {
    const { searchParams, pathname } = new URL(route.request().url());
    const id = pathname.split("/").at(-2);
    const view = server.views.find((item) => item.id === id);
    if (!view) return route.fulfill({ status: 404 });
    const override = searchParams.get("filter");
    const filter = override ?? view.filter;
    const headers = { "X-View-Revision": view.revision };
    function rows(items: TaskDto[], total = items.length) {
      const data = pathname.endsWith("/roadmap-tasks")
        ? items.map((task) => ({ task, start: task.start, end: task.end }))
        : items;
      return { ...list(data, total), headers };
    }
    const offset = Number(searchParams.get("offset"));
    expect(searchParams.get("limit")).toBe("100");
    server.pages.push({ filter: override, offset });
    if (filter && server.denyFilter) return route.fulfill({ status: 403 });
    if (filter === invalid)
      return route.fulfill({
        status: 400,
        json: {
          error: message,
          code: "VALIDATION_ERROR",
          field: "filter",
          details: { start: 14, end: 15 },
        },
      });
    if (filter === query) {
      const ordered = view.sort.length
        ? [server.current, matching[0]]
        : [matching[0], server.current];
      const visible = server.filterRows(ordered);
      return route.fulfill(rows(visible.slice(offset, offset + 1), visible.length));
    }
    expect(filter).toBe("");
    if (view.sort.length) {
      const ordered = [task, all[2], all[0]];
      return route.fulfill(rows(ordered.slice(offset, offset + 1), ordered.length));
    }
    return route.fulfill(rows(all));
  });
  return server;
}

const input = (page: Page) => page.getByRole("combobox", { name: "Filter tasks" });
const button = (page: Page, name: string) => page.getByRole("button", { name, exact: true });
const aggregatePath = `${projectPath}/views/${viewIds.table}/aggregates?*`;
const twoEstimates = { taskCount: 2, valueCount: 2, sum: 12, average: 6, min: 4, max: 8 };

async function openView(page: Page, layout: "table" | "board", filter?: string, status = 200) {
  await Promise.all([
    page.waitForResponse(
      (response) =>
        response.status() === status &&
        new URL(response.url()).pathname === `${projectPath}/views/${viewIds[layout]}/tasks`,
      { timeout: 15000 }
    ),
    page.goto(url(layout, filter)),
  ]);
}

test("Table slices the saved filter with keyboard controls and reversible URL state", async ({
  page,
}) => {
  const server = await serve(page);
  server.views = server.views.map((view) =>
    view.layout === "table" ? { ...view, filter: query } : view
  );
  const empty = { taskCount: 0, valueCount: 0, sum: 0, average: null, min: null, max: null };
  const sliced = `${query} status:todo`;
  const explicit = "status:todo priority:high";
  const requests: string[] = [];
  await page.route(`${projectPath}/views/${viewIds.table}/tasks?*`, (route) => {
    const filter = new URL(route.request().url()).searchParams.get("filter");
    if (filter === null) return route.fallback();
    requests.push(filter);
    const items = filter === explicit ? [all[2]] : [];
    return route.fulfill({
      headers: { "X-View-Revision": "1" },
      json: { items, total: items.length },
    });
  });
  const aggregates: (string | null)[] = [];
  await page.route(aggregatePath, (route) => {
    const filter = new URL(route.request().url()).searchParams.get("filter");
    aggregates.push(filter);
    return route.fulfill({
      headers: { "X-View-Revision": "1" },
      json: { data: { overall: filter === sliced ? empty : twoEstimates, groups: [] } },
    });
  });

  await page.setViewportSize({ width: 390, height: 844 });
  await openView(page, "table");
  await expect(button(page, task.title)).toBeVisible();
  await openDisplay(page);
  await page.getByLabel("Summarize").selectOption("estimate");
  const field = page.getByRole("combobox", { name: "Slice By" });
  await openDisplay(page);
  await field.press("ArrowDown");
  await expect(field).toHaveValue("status");
  const values = page.getByRole("group", { name: "Slice values" });
  await expect(values.getByRole("button", { name: "All" })).toHaveAttribute("aria-pressed", "true");
  const todo = values.getByRole("button", { name: "Todo" });
  await todo.press("Enter");
  await expect(todo).toBeFocused();
  await expect(todo).toHaveAttribute("aria-pressed", "true");
  await expect(page.getByText("No tasks match this filter.")).toBeVisible();
  expect(requests).toEqual([sliced]);
  await expect.poll(() => aggregates.at(-1)).toBe(sliced);
  await expect(input(page)).toHaveValue(query);
  expect(appliedFilter(page)).toBeNull();
  await expect(page).toHaveURL(/slice=status%3Atodo$/);
  await page.reload();
  await expect(todo).toHaveAttribute("aria-pressed", "true");
  await expect(page.getByText("No tasks match this filter.")).toBeVisible();

  await values.getByRole("button", { name: "All" }).press("Space");
  await expect(button(page, task.title)).toBeVisible();
  await page.goBack();
  await expect(todo).toHaveAttribute("aria-pressed", "true");
  await expect(page.getByText("No tasks match this filter.")).toBeVisible();
  await page.goto(`${url("table", "status:todo")}&slice=priority%3Ahigh`);
  await expect(values.getByRole("button", { name: "High" })).toHaveAttribute(
    "aria-pressed",
    "true"
  );
  await expect(button(page, all[2].title)).toBeVisible();
  expect(requests.at(-1)).toBe(explicit);
  expect(appliedFilter(page)).toBe("status:todo");
  expect(server.writes).toEqual([]);
  expect(await page.evaluate(() => document.documentElement.scrollWidth - innerWidth)).toBe(0);
});

test("iteration progress applies the Table filter to both counts and shows defined empty cycles", async ({
  page,
}) => {
  await serve(page);
  const scope = `${projectPath}/views/${viewIds.table}/iteration-progress?*`;
  const filters: (string | null)[] = [];
  await page.route(scope, (route) => {
    const params = new URL(route.request().url()).searchParams;
    expect(params.get("limit")).toBe("12");
    expect(params.get("offset")).toBe("0");
    filters.push(params.get("filter"));
    const iteration = {
      id: "01994860-38b2-7123-8316-78234be12245",
      ordinal: 1,
      durationDays: 2,
      firstDate: "2026-03-01",
      lastDate: "2026-03-02",
      name: "Discovery",
    };
    return route.fulfill({
      headers: { "X-View-Revision": "1" },
      json: {
        total: 2,
        items: [
          {
            fieldId: "01994860-38b2-7123-8316-78234be12244",
            fieldTitle: "Sprints",
            iteration: {
              ...iteration,
              id: "01994860-38b2-7123-8316-78234be12246",
              ordinal: 2,
              name: null,
              firstDate: "2026-03-03",
              lastDate: "2026-03-04",
            },
            planned: 0,
            done: 0,
          },
          {
            fieldId: "01994860-38b2-7123-8316-78234be12244",
            fieldTitle: "Sprints",
            iteration,
            planned: 3,
            done: 1,
          },
        ],
      },
    });
  });
  await openView(page, "table", query);
  await expect(button(page, task.title)).toBeVisible();
  expect(filters).toEqual([]);
  await page.getByText("Iteration Progress", { exact: true }).click();
  const result = page.getByRole("table", { name: "Iteration progress", exact: true });
  await expect(result.getByRole("rowheader")).toHaveText([
    "Sprints · Iteration 2",
    "Sprints · Discovery",
  ]);
  await expect(result.getByRole("cell")).toHaveText([
    "2026-03-03 – 2026-03-04",
    "0",
    "0",
    "2026-03-01 – 2026-03-02",
    "3",
    "1",
  ]);
  expect(filters).toEqual([query]);
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
});

test("project history shows only recorded observations despite the active view filter", async ({
  page,
}) => {
  const server = await serve(page);
  let data: { day: string; progress: { done: number; total: number } }[] = [];
  const requests: string[] = [];
  await page.route(`${projectPath}/progress-history`, (route) => {
    const request = route.request();
    expect(request.headers()["x-milestones-owner"]).toBe(server.user.id);
    requests.push(new URL(request.url()).search);
    return route.fulfill({ json: { data } });
  });
  await openView(page, "table", query);
  await expect(button(page, task.title)).toBeVisible();
  expect(requests).toEqual([]);
  const disclosure = page.getByText("Project Progress History", { exact: true });
  await disclosure.click();
  await expect(page.getByText("No project observations have been recorded yet.")).toBeVisible();
  await disclosure.click();
  data = [
    { day: "2026-02-20", progress: { done: 0, total: 7 } },
    { day: "2026-03-23", progress: { done: 1, total: 9 } },
    { day: "2026-03-25", progress: { done: 4, total: 10 } },
  ];
  await disclosure.click();
  await expect(page.getByText(/Whole-project task counts recorded in UTC/)).toBeVisible();
  const table = page.getByRole("table", { name: "Recorded project progress" });
  await expect(table.getByRole("rowheader")).toHaveText(["2026-02-20", "2026-03-23", "2026-03-25"]);
  await page.getByLabel("History Range").selectOption("month");
  await expect(table.getByRole("rowheader")).toHaveText(["2026-03-23", "2026-03-25"]);
  await expect(table.getByRole("row", { name: /^2026-03-25/ }).getByRole("cell")).toHaveText([
    "10",
    "4",
  ]);
  const [csv] = await Promise.all([
    page.waitForEvent("download"),
    button(page, "Download CSV").click(),
  ]);
  expect(csv.suggestedFilename()).toBe("milestones-project-progress.csv");
  expect(await readFile(await csv.path(), "utf8")).toBe(
    "date,total,done\r\n2026-03-23,9,1\r\n2026-03-25,10,4\r\n"
  );
  const [png] = await Promise.all([
    page.waitForEvent("download"),
    button(page, "Download PNG").click(),
  ]);
  expect(png.suggestedFilename()).toBe("milestones-project-progress.png");
  const image = await readFile(await png.path());
  expect(image.subarray(0, 8)).toEqual(Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]));
  expect(requests).toEqual(["", ""]);
});

test("Table summary uses the full saved and explicitly cleared filter results", async ({
  page,
}) => {
  const server = await serve(page);
  server.views = server.views.map((view) =>
    view.layout === "table" ? { ...view, filter: query } : view
  );
  const requests: string[] = [];
  await page.route(aggregatePath, (route) => {
    const search = new URL(route.request().url()).searchParams;
    requests.push(search.toString());
    const overall = search.has("filter") ? { ...twoEstimates, taskCount: 3 } : twoEstimates;
    const group = { kind: "status", status: "inProgress", stats: overall };
    return route.fulfill({
      headers: { "X-View-Revision": "1" },
      json: { data: { overall, groups: search.has("groupBy") ? [group] : [] } },
    });
  });
  await openView(page, "table");
  await expect(button(page, "Find a guide")).toBeVisible();
  await expect(button(page, task.title)).toBeVisible();
  expect(server.pages).toEqual([
    { filter: null, offset: 0 },
    { filter: null, offset: 1 },
  ]);
  expect(requests).toEqual([]);
  const summary = page.getByRole("table", { name: "Estimate summary" });
  await expect(summary).toHaveCount(0);
  await openDisplay(page);
  await page.getByLabel("Summarize").selectOption("estimate");
  const overall = summary.getByRole("row", { name: /^Overall/ });
  await expect(overall.getByRole("cell")).toHaveText(["2", "2", "12", "6", "4", "8"]);
  await openDisplay(page);
  await page.getByLabel("Group by").selectOption("status");
  await expect(summary.getByRole("row", { name: /^In Progress/ })).toBeVisible();
  await openDisplay(page);
  await page.getByLabel("Chart").selectOption("tasks");
  const counts = page.getByRole("list", { name: "Task count by status" });
  await expect(counts.getByRole("listitem")).toHaveText("In Progress2");
  await button(page, "Clear").click();
  await expect.poll(() => appliedFilter(page)).toBe("");
  await expect(overall.getByRole("cell")).toHaveText(["3", "2", "12", "6", "4", "8"]);
  await expect(counts.getByRole("listitem")).toHaveText("In Progress3");
  await openDisplay(page);
  await page.getByLabel("Chart").selectOption("sum");
  await expect(
    page.getByRole("list", { name: "Estimate sum by status" }).getByRole("listitem")
  ).toHaveText("In Progress12");
  expect(requests).toEqual([
    "field=estimate",
    "field=estimate&groupBy=status",
    "field=estimate&groupBy=status&filter=",
  ]);
  await openDisplay(page);
  await page.getByLabel("Summarize").selectOption("");
  await expect(summary).toHaveCount(0);
  await expect(page.getByRole("list", { name: "Estimate sum by status" })).toHaveCount(0);
});

test("shares one filtered summary with status and priority rows and distinguishes missing from zero", async ({
  page,
}) => {
  const server = await serve(page);
  server.views = server.views.map((view) =>
    view.layout === "table" ? { ...view, filter: query, tableGrouping: "status" } : view
  );
  server.filterRows = (items) =>
    items.map((item) => (item.id === task.id ? { ...item, priority: "urgent" } : item));
  const zero: NumberStatsDto = { taskCount: 1, valueCount: 1, sum: 0, average: 0, min: 0, max: 0 };
  const missing: NumberStatsDto = { ...zero, valueCount: 0, average: null, min: null, max: null };
  const overall = { ...zero, taskCount: 2 };
  const requests: string[] = [];
  const priorityStarted = Promise.withResolvers<void>();
  const releasePriority = Promise.withResolvers<void>();
  await page.route(aggregatePath, async (route) => {
    const search = new URL(route.request().url()).searchParams;
    requests.push(search.toString());
    const explicit = search.has("filter");
    const priority = search.get("groupBy") === "priority";
    if (priority && !explicit) {
      priorityStarted.resolve();
      await releasePriority.promise;
    }
    const groups = priority
      ? explicit
        ? [{ kind: "priority", priority: "high", stats: { ...twoEstimates, taskCount: 3 } }]
        : [
            { kind: "priority", priority: "high", stats: missing },
            { kind: "priority", priority: "urgent", stats: zero },
          ]
      : [{ kind: "status", status: "inProgress", stats: overall }];
    return route.fulfill({
      headers: { "X-View-Revision": "1" },
      json: { data: { overall: explicit ? { ...twoEstimates, taskCount: 3 } : overall, groups } },
    });
  });

  await page.goto(url("table"));
  await openDisplay(page);
  await page.getByLabel("Summarize").selectOption("estimate");
  const table = page.getByRole("region", { name: "Task Table" });
  const sums = table.locator(".table-sum");
  await expect(sums).toHaveText(["Estimate Sum0", "Total Estimate0"]);
  await expect(page.getByRole("combobox", { name: "Group by", exact: true })).toHaveValue("rows");
  await button(page, "In Progress 2 tasks").press("Enter");
  await expect(table.getByRole("button", { name: task.title })).toHaveCount(0);
  await expect(sums).toHaveText(["Estimate Sum0", "Total Estimate0"]);

  try {
    await openDisplay(page);
    await page.getByLabel("Group Rows By").selectOption("priority");
    await priorityStarted.promise;
    await expect(sums).toHaveCount(0);
  } finally {
    releasePriority.resolve();
  }
  await expect(button(page, "Urgent 1 task")).toBeVisible();
  await expect(button(page, "High 1 task")).toBeVisible();
  await expect(sums).toHaveText(["Estimate Sum0", "Estimate SumNo values", "Total Estimate0"]);
  await button(page, "Clear").click();
  await expect.poll(() => appliedFilter(page)).toBe("");
  await expect(sums).toHaveText(["Estimate Sum12", "Total Estimate12"]);
  expect(requests).toEqual([
    "field=estimate&groupBy=status",
    "field=estimate&groupBy=priority",
    "field=estimate&groupBy=priority&filter=",
  ]);
});

test("Table summary discards a superseded request and clears private data on denial", async ({
  page,
}) => {
  test.setTimeout(60_000);
  const server = await serve(page);
  const release = Promise.withResolvers<void>();
  const started = Promise.withResolvers<void>();
  let denied = false;
  await page.route(aggregatePath, async (route) => {
    const search = new URL(route.request().url()).searchParams;
    if (denied) return route.fulfill({ status: 403 });
    if (search.get("filter") === query) {
      started.resolve();
      await release.promise;
      return route.fulfill({
        headers: { "X-View-Revision": "1" },
        json: { data: { overall: twoEstimates, groups: [] } },
      });
    }
    const overall = { ...twoEstimates, taskCount: 3, sum: 8, average: 4, min: 2, max: 6 };
    return route.fulfill({
      headers: { "X-View-Revision": "1" },
      json: { data: { overall, groups: [] } },
    });
  });

  await openView(page, "table", query);
  await expect(button(page, task.title)).toBeVisible();
  const summary = page.getByRole("table", { name: "Estimate summary" });
  const overall = summary.getByRole("row", { name: /^Overall/ });
  await openDisplay(page);
  await page.getByLabel("Summarize").selectOption("estimate");
  await started.promise;
  const stale = page.waitForResponse((response) => {
    const requestUrl = new URL(response.url());
    return (
      response.ok() &&
      requestUrl.pathname.endsWith("/aggregates") &&
      requestUrl.searchParams.get("filter") === query
    );
  });
  const current = ["3", "2", "8", "4", "2", "6"];
  try {
    await button(page, "Clear").click();
    await expect(overall.getByRole("cell")).toHaveText(current);
  } finally {
    release.resolve();
  }
  await (await stale).finished();
  await expect(overall.getByRole("cell")).toHaveText(current);

  const recheck = Promise.withResolvers<void>();
  await page.route("**/web/api/auth/me", async (route) => {
    await recheck.promise;
    await route.fulfill({ json: { data: { ...server.user, disabled: true } } });
  });
  denied = true;
  await button(page, "Refresh").click();
  try {
    await expect(summary).toHaveCount(0);
    await expect(button(page, task.title)).toHaveCount(0);
  } finally {
    recheck.resolve();
  }
  await expect(page.getByText(/account is disabled/)).toBeVisible();
});

test("Table summary discovers live Number fields on demand and checks the view revision", async ({
  page,
}) => {
  const server = await serve(page);
  server.views = server.views.map((view) =>
    view.layout === "table" ? { ...view, revision: "9" } : view
  );
  const fields = [
    { id: "01994860-38b2-7123-8316-78234be12236", title: "Notes", type: "text" },
    { id: "01994860-38b2-7123-8316-78234be12237", title: "Cost", type: "number" },
  ].map((field, order) => ({
    createdAt: date,
    updatedAt: date,
    revision: record.revision,
    ...field,
    projectId: project.id,
    order,
    unit: null,
  }));
  const retiredField = "01994860-38b2-7123-8316-78234be12238";
  const pages: number[] = [];
  const reads: string[] = [];
  await page.route(`${projectPath}/fields?*`, (route) => {
    const params = new URL(route.request().url()).searchParams;
    const offset = Number(params.get("offset"));
    expect([...params.keys()]).toEqual(["limit", "offset"]);
    pages.push(offset);
    // This endpoint returns only live fields, so the retired Number is absent.
    return route.fulfill(list(fields.slice(offset, offset + 1), fields.length));
  });
  await page.route(aggregatePath, (route) => {
    const params = new URL(route.request().url()).searchParams;
    reads.push(params.toString());
    return route.fulfill({
      headers: { "X-View-Revision": params.has("groupBy") ? "8" : "9" },
      json: { data: { overall: twoEstimates, groups: [] } },
    });
  });
  await openView(page, "table", query);
  await expect(button(page, task.title)).toBeVisible();
  expect(pages).toEqual([]);
  expect(reads).toEqual([]);
  const selector = page.getByLabel("Summarize");
  await openDisplay(page);
  await selector.selectOption("number");
  const field = `number.${fields[1].id}`;
  await expect(selector.locator(`option[value="${field}"]`)).toHaveText("Cost");
  await expect(selector.locator(`option[value="number.${retiredField}"]`)).toHaveCount(0);
  await expect(selector.locator("option")).toHaveText(["Off", "Estimate", "Number field", "Cost"]);
  expect(pages).toEqual([0, 1]);
  expect(reads).toEqual([]);
  await selector.selectOption(field);
  const summary = page.getByRole("table", { name: "Cost summary" });
  await expect(summary.getByRole("row", { name: /^Overall/ }).getByRole("cell")).toHaveText([
    "2",
    "2",
    "12",
    "6",
    "4",
    "8",
  ]);
  const total = page
    .getByRole("region", { name: "Task Table" })
    .locator(".table-sum[data-overall]");
  await expect(total).toHaveText("Total Cost12");
  expect(reads).toEqual([new URLSearchParams({ field, filter: query }).toString()]);
  await openDisplay(page);
  await page.getByLabel("Group by").selectOption("priority");
  await expect(page.getByRole("alert")).toHaveText("Couldn’t load the summary.");
  await expect(summary).toHaveCount(0);
  await expect(total).toHaveCount(0);
  expect(reads.at(-1)).toBe(
    new URLSearchParams({ field, groupBy: "priority", filter: query }).toString()
  );
});

test("applies on Enter, requests each filtered page, and keeps the query in the view link", async ({
  page,
}) => {
  const server = await serve(page);
  await openView(page, "table");
  await expect(button(page, "Move Check baggage")).toBeVisible();
  await input(page).pressSequentially(query);
  expect(server.pages).toEqual([{ filter: null, offset: 0 }]);
  await expect.poll(() => appliedFilter(page)).toBeNull();
  await input(page).press("Enter");
  await expect.poll(() => appliedFilter(page)).toBe(query);
  await expect
    .poll(() => server.pages)
    .toEqual([
      { filter: null, offset: 0 },
      { filter: query, offset: 0 },
      { filter: query, offset: 1 },
    ]);
  await expect(button(page, task.title)).toBeVisible();
  await expect(button(page, "Find a guide")).toBeVisible();
  await expect(button(page, "Check baggage")).toHaveCount(0);
  await expect(page.getByRole("button", { name: /^Move / })).toHaveCount(0);
  await button(page, task.title).click();
  await expect(page.getByRole("dialog", { name: "Task Details" })).toBeVisible();
  await page.getByRole("dialog").getByRole("button", { name: "Cancel" }).click();
  await page.reload();
  await expect(input(page)).toHaveValue(query);
  await expect(button(page, task.title)).toBeVisible();
  await button(page, "Clear").click();
  await expect.poll(() => appliedFilter(page)).toBeNull();
  await expect(button(page, "Move Check baggage")).toBeVisible();
  await page.goBack();
  await expect(input(page)).toHaveValue(query);
  await expect(button(page, "Check baggage")).toHaveCount(0);
});

test("suggests filter completions without changing earlier quoted or negated terms", async ({
  page,
}) => {
  const server = await serve(page);
  await page.goto(url("table"));
  const field = input(page);
  await field.fill('goal:"Trip planning" -sta');
  const choices = page.locator("datalist option");
  await expect(choices).toHaveCount(4);
  await expect(choices.first()).toHaveAttribute("value", 'goal:"Trip planning" -status:todo');
  await field.fill('goal:"Trip planning -sta');
  await expect(choices).toHaveCount(0);
  expect(server.pages).toEqual([{ filter: null, offset: 0 }]);
});

test("shows the server message and selects its Unicode span in a shared invalid link", async ({
  page,
}) => {
  await serve(page);
  await openView(page, "table", invalid, 400);
  await expect(page.getByRole("alert")).toHaveText(message);
  await expect(input(page)).toHaveAttribute("aria-invalid", "true");
  await expect(input(page)).toHaveValue(invalid);
  expect(
    await input(page).evaluate((element: HTMLInputElement) =>
      element.value.slice(element.selectionStart ?? 0, element.selectionEnd ?? 0)
    )
  ).toBe("😀");
  await expect(page.getByText(task.title)).toHaveCount(0);
  await input(page).fill(query);
  await button(page, "Apply").click();
  await expect(button(page, task.title)).toBeVisible();
  await expect(page.getByRole("alert")).toHaveCount(0);
});

test("keeps filtered Board cards editable and archives readable", async ({ page }) => {
  const server = await serve(page);
  await openView(page, "board", query);
  const card = page.getByRole("button", { name: /^Book train/ });
  await expect(card).toBeVisible();
  await expect(page.getByRole("button", { name: /^Move / })).toHaveCount(0);
  await card.click();
  await expect(page.getByRole("dialog", { name: "Task Details" })).toBeVisible();

  server.archived = true;
  await page.reload();
  await expect(page.getByText("Archived", { exact: true })).toBeVisible();
  await expect(page.getByText(task.title)).toBeVisible();
  await expect(card).toHaveCount(0);
  await expect(page.getByRole("button", { name: /^Move / })).toHaveCount(0);
  await expect(input(page)).toHaveValue(query);
});

test("saves and undoes Roadmap date changes while a filter is active", async ({ page }) => {
  const server = await serve(page);
  server.filterRows = (items) => (server.current.revision === "13" ? [] : items);
  await page.clock.setFixedTime(new Date("2026-03-25T12:00:00Z"));
  await page.route(`${projectPath}/views/${viewIds.roadmap}/tasks/${task.id}/dates`, (route) => {
    const request = route.request();
    expect(request.method()).toBe("PUT");
    expect(request.headers()["if-match"]).toBe('"1"');
    const before = server.current.revision;
    const moving = before === task.revision;
    const end = moving ? "2026-03-26" : task.end;
    expect(request.postDataJSON()).toEqual({
      taskRevision: moving ? "12" : "13",
      start: task.start,
      end,
    });
    const revision = moving ? "13" : "14";
    server.current = { ...task, end, revision };
    return route.fulfill({
      headers: { "X-View-Revision": "1" },
      json: { data: { taskRevision: revision, start: task.start, end } },
    });
  });
  await page.goto(url("roadmap", query));
  const due = button(page, `Change due date for ${task.title}`);
  await due.press("ArrowRight");
  await expect(page.getByText("No tasks match this filter.")).toBeVisible();
  await expect(input(page)).toHaveValue(query);
  expect(server.pages.map((page) => page.filter)).toEqual([query, query, query]);
  await button(page, "Undo Schedule Change").click();
  await expect(page.getByRole("button", { name: /^Open Book train/ })).toHaveAccessibleName(
    /25 Mar/
  );
  await expect(page.getByText("Previous dates restored.")).toBeVisible();
  await expect(input(page)).toHaveValue(query);
});

test("keeps a newer Roadmap date when an undo is stale", async ({ page }) => {
  const server = await serve(page);
  await page.clock.setFixedTime(new Date("2026-03-25T12:00:00Z"));
  await page.route(`${projectPath}/views/${viewIds.roadmap}/tasks/${task.id}/dates`, (route) => {
    const { taskRevision } = route.request().postDataJSON();
    if (taskRevision === "12") {
      server.current = { ...task, end: "2026-03-26", revision: "13" };
      return route.fulfill({
        headers: { "X-View-Revision": "1" },
        json: { data: { taskRevision: "13", start: task.start, end: server.current.end } },
      });
    }
    expect(taskRevision).toBe("13");
    server.current = { ...task, end: "2026-03-30", revision: "14" };
    return route.fulfill({ status: 412, json: { error: "The task changed." } });
  });
  await page.goto(url("roadmap", query));
  await button(page, `Change due date for ${task.title}`).press("ArrowRight");
  await button(page, "Undo Schedule Change").click();
  await expect(page.getByText("The task or view changed. Review the current dates.")).toBeVisible();
  await expect(page.getByRole("button", { name: /^Open Book train/ })).toHaveAccessibleName(
    /30 Mar/
  );
});

test("wipes private tasks if a filtered request is forbidden", async ({ page }) => {
  const server = await serve(page);
  await page.goto(url("table"));
  await expect(button(page, task.title)).toBeVisible();
  server.denyFilter = true;
  const recheck = Promise.withResolvers<void>();
  await page.route("**/web/api/auth/me", async (route) => {
    await recheck.promise;
    await route.fulfill({ status: 401 });
  });
  await input(page).fill(query);
  await button(page, "Apply").click();
  await expect(page.getByText(task.title)).toHaveCount(0);
  await expect(page.getByRole("navigation", { name: "Views" })).toHaveCount(0);
  recheck.resolve();
});

const editor = (page: Page) => page.getByRole("dialog", { name: "Edit View" });
const defaultFilter = (page: Page) => editor(page).getByLabel("Default Task Filter");

test("saves and clears a default filter together with other view changes", async ({ page }) => {
  test.setTimeout(60_000);
  const server = await serve(page);
  await page.goto(url("table"));
  await openDisplay(page);
  await button(page, "Edit View").click();
  await editor(page).getByLabel("View Name").fill("Trip Table");
  await defaultFilter(page).fill(query);
  await expect(editor(page).getByRole("status")).toHaveText("Unsaved changes");
  await editor(page).getByRole("button", { name: "Save Changes" }).click();
  await expect(input(page)).toHaveValue(query);
  await expect(button(page, task.title)).toBeVisible();
  await expect(button(page, "Check baggage")).toHaveCount(0);
  await expect(page.getByRole("button", { name: /^Move / })).toHaveCount(0);
  expect(server.writes).toEqual([
    { revision: '"1"', body: { title: "Trip Table", filter: query } },
  ]);
  expect(server.pages.slice(-2)).toEqual([
    { filter: null, offset: 0 },
    { filter: null, offset: 1 },
  ]);
  await expect.poll(() => appliedFilter(page)).toBeNull();
  await page.reload();
  await expect(input(page)).toHaveValue(query);
  await expect(button(page, task.title)).toBeVisible();

  await page.getByRole("link", { name: "Board" }).click();
  await expect(input(page)).toHaveValue("");
  await expect(page.getByText("Check baggage")).toBeVisible();
  await page.getByRole("link", { name: "Trip Table" }).click();
  await expect(input(page)).toHaveValue(query);

  await openDisplay(page);
  await button(page, "Edit View").click();
  await defaultFilter(page).fill("");
  await editor(page).getByRole("button", { name: "Save Changes" }).click();
  await expect(input(page)).toHaveValue("");
  await expect(button(page, "Move Check baggage")).toBeVisible();
  expect(server.writes.at(-1)).toEqual({ revision: '"2"', body: { filter: "" } });
  await page.reload();
  await expect(button(page, "Move Check baggage")).toBeVisible();
});

test("keeps an explicitly empty link and discards a default filter draft", async ({ page }) => {
  const server = await serve(page);
  server.views[0].filter = query;
  await page.goto(url("table"));
  await expect(input(page)).toHaveValue(query);
  await button(page, "Clear").click();
  await expect.poll(() => appliedFilter(page)).toBe("");
  await expect(button(page, "Move Check baggage")).toBeVisible();
  expect(server.pages.at(-1)).toEqual({ filter: "", offset: 0 });
  await page.reload();
  await expect(input(page)).toHaveValue("");
  await expect(button(page, "Check baggage")).toBeVisible();

  await openDisplay(page);
  await button(page, "Edit View").click();
  await expect(defaultFilter(page)).toHaveValue(query);
  await defaultFilter(page).fill("");
  await expect(editor(page).getByRole("status")).toHaveText("Unsaved changes");
  await editor(page).getByRole("button", { name: "Discard" }).click();
  await expect(editor(page)).toHaveCount(0);
  expect(server.writes).toEqual([]);
  expect(server.views[0].filter).toBe(query);

  await openDisplay(page);
  await button(page, "Edit View").click();
  await editor(page).getByLabel("View Name").fill("Unfiltered Preview");
  await editor(page).getByRole("button", { name: "Save Changes" }).click();
  await expect(button(page, "Check baggage")).toBeVisible();
  await expect.poll(() => appliedFilter(page)).toBe("");
  expect(server.writes).toEqual([{ revision: '"1"', body: { title: "Unfiltered Preview" } }]);
  await page.goto(url("table"));
  await expect(input(page)).toHaveValue(query);
  await expect(button(page, task.title)).toBeVisible();
  await expect(button(page, "Check baggage")).toHaveCount(0);
});

test("holds a stale filter draft for review and uses the new view revision", async ({ page }) => {
  const server = await serve(page);
  await page.goto(url("table", ""));
  await openDisplay(page);
  await button(page, "Edit View").click();
  await defaultFilter(page).fill(query);
  server.views[0] = { ...server.views[0], title: "Another title", revision: "2" };
  await editor(page).getByRole("button", { name: "Save Changes" }).click();
  await expect(editor(page).getByRole("alert")).toHaveText(
    "The view changed. Refresh to review your changes."
  );
  await editor(page).getByRole("button", { name: "Refresh" }).click();
  await expect(editor(page).getByRole("status")).toHaveText(
    "Review your changes against the current view before saving."
  );
  await expect(defaultFilter(page)).toHaveValue(query);
  await expect(editor(page).getByLabel("View Name")).toHaveValue("Another title");
  expect(server.writes).toEqual([{ revision: '"1"', body: { filter: query } }]);

  await editor(page).getByRole("button", { name: "Save Changes" }).click();
  await expect(editor(page)).toHaveCount(0);
  await expect(input(page)).toHaveValue(query);
  await expect(button(page, task.title)).toBeVisible();
  await expect.poll(() => appliedFilter(page)).toBeNull();
  expect(server.writes.at(-1)).toEqual({ revision: '"2"', body: { filter: query } });
});

test("refreshes the current link after browser navigation during a view save", async ({ page }) => {
  const server = await serve(page);
  await page.goto(url("table"));
  await input(page).fill(query);
  await button(page, "Apply").click();
  await expect(button(page, task.title)).toBeVisible();
  await openDisplay(page);
  await button(page, "Edit View").click();
  await editor(page).getByLabel("View Name").fill("A new title");

  const write = Promise.withResolvers<void>();
  server.beforePatch = write.promise;
  await editor(page).getByRole("button", { name: "Save Changes" }).click();
  await expect.poll(() => server.writes.length).toBe(1);
  await page.goBack();
  await expect.poll(() => appliedFilter(page)).toBeNull();
  write.resolve();

  await expect(editor(page)).toHaveCount(0);
  await expect(page.getByRole("link", { name: "A new title" })).toBeVisible();
  await expect(button(page, "Move Check baggage")).toBeVisible();
  expect(server.pages.at(-1)?.filter).toBeNull();
});

test("loads the current account's default after the browser session changes", async ({ page }) => {
  const server = await serve(page);
  server.views[0].filter = query;
  await page.goto(url("table"));
  await expect(input(page)).toHaveValue(query);
  await expect(button(page, task.title)).toBeVisible();

  server.user = {
    ...server.user,
    id: "01994860-38b2-7123-8316-78234be12231",
    username: "taylor",
    displayName: "Taylor Chen",
  };
  server.views = projectViews(project.id);
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));

  await expect(input(page)).toHaveValue("");
  await expect(button(page, "Move Check baggage")).toBeVisible();
});

test("saves ordered sort levels and a default filter together and restores manual order", async ({
  page,
}) => {
  const server = await serve(page);
  const titles = page.locator("[data-task-row] .task-name");
  await page.goto(url("table"));
  await openDisplay(page);
  await button(page, "Edit View").click();
  await editor(page)
    .getByRole("combobox", { name: "Sort By", exact: true })
    .selectOption("priority");
  await editor(page)
    .getByRole("combobox", { name: "Sort Direction", exact: true })
    .selectOption("desc");
  const secondary = editor(page).getByRole("combobox", { name: "Then By", exact: true });
  await expect(secondary.getByRole("option", { name: "Priority" })).toHaveCount(0);
  await secondary.selectOption("title");
  await defaultFilter(page).fill(query);
  await editor(page).getByRole("button", { name: "Save Changes" }).click();
  const sort: ViewDto["sort"] = [
    { field: "priority", direction: "desc" },
    { field: "title", direction: "asc" },
  ];
  await expect(titles).toHaveText([task.title, matching[0].title]);
  expect(server.writes).toEqual([{ revision: '"1"', body: { sort, filter: query } }]);
  expect(server.pages.slice(-2).map(({ offset }) => offset)).toEqual([0, 1]);

  await page.reload();
  await expect(titles).toHaveText([task.title, matching[0].title]);
  await button(page, "Clear").click();
  await expect(titles).toHaveText([task.title, all[2].title, matching[0].title]);
  await expect(page.getByRole("button", { name: /^Move / })).toHaveCount(0);

  await openDisplay(page);
  await button(page, "Edit View").click();
  const primary = editor(page).getByRole("combobox", { name: "Sort By", exact: true });
  await expect(primary).toHaveValue("priority");
  await expect(secondary).toHaveValue("title");
  await primary.selectOption("");
  await expect(secondary).toHaveCount(0);
  await editor(page).getByRole("button", { name: "Save Changes" }).click();
  await expect(titles).toHaveText(all.map(({ title }) => title));
  await expect(button(page, "Move Check baggage")).toBeVisible();
  expect(server.writes.at(-1)).toEqual({ revision: '"2"', body: { sort: [] } });
  await expect.poll(() => appliedFilter(page)).toBe("");

  server.views[2].sort = sort;
  await page.getByRole("link", { name: "Roadmap" }).click();
  await expect(page.locator(".timeline-body .task-name")).toHaveText([
    task.title,
    all[2].title,
    matching[0].title,
  ]);
});
