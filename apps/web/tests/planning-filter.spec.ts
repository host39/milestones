import type { ProjectDto, TaskDto } from "@milestones/contracts";
import { expect, type Page, test } from "@playwright/test";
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

function url(layout: keyof typeof viewIds, filter = "") {
  const path = `/#/projects/${project.id}/views/${viewIds[layout]}`;
  return filter ? `${path}?${new URLSearchParams({ filter })}` : path;
}

function appliedFilter(page: Page) {
  return new URLSearchParams(new URL(page.url()).hash.split("?")[1]).get("filter");
}

async function serve(page: Page) {
  const server = {
    current: task,
    archived: false,
    denyFilter: false,
    pages: [] as { filter: string | null; offset: number }[],
  };
  const user = {
    ...record,
    id: "01994860-38b2-7123-8316-78234be12230",
    username: "casey",
    displayName: "Casey Chen",
    role: "administrator",
    pending: false,
    disabled: false,
  };
  await page.route("**/web/api/auth/me", (route) => route.fulfill({ json: { data: user } }));
  await page.route("**/web/api/v1/goals?*", (route) => route.fulfill(list([])));
  await page.route("**/web/api/v1/projects?*", (route) => {
    const archived = new URL(route.request().url()).searchParams.get("archived") === "true";
    const items = archived === server.archived ? [{ ...project, archived }] : [];
    return route.fulfill(list(items));
  });
  await page.route(`${projectPath}/views?*`, (route) =>
    route.fulfill(list(projectViews(project.id)))
  );
  await page.route(`${projectPath}/views/*/tasks?*`, (route) => {
    const { searchParams } = new URL(route.request().url());
    const filter = searchParams.get("filter");
    const offset = Number(searchParams.get("offset"));
    expect(searchParams.get("limit")).toBe("100");
    server.pages.push({ filter, offset });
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
    if (filter === query)
      return route.fulfill({
        ...list([matching[0], server.current].slice(offset, offset + 1), matching.length),
        headers: { "X-View-Revision": "1" },
      });
    expect(filter).toBeNull();
    return route.fulfill({ ...list(all), headers: { "X-View-Revision": "1" } });
  });
  return server;
}

const input = (page: Page) => page.getByRole("searchbox", { name: "Filter tasks" });
const button = (page: Page, name: string) => page.getByRole("button", { name, exact: true });

test("applies on Enter, requests each filtered page, and keeps the query in the view link", async ({
  page,
}) => {
  const server = await serve(page);
  await page.goto(url("table"));
  await expect(button(page, "Move Check baggage")).toBeVisible();
  await input(page).pressSequentially(query);
  expect(server.pages).toEqual([{ filter: null, offset: 0 }]);
  await expect.poll(() => appliedFilter(page)).toBeNull();
  await input(page).press("Enter");
  await expect.poll(() => appliedFilter(page)).toBe(query);
  await expect(button(page, task.title)).toBeVisible();
  await expect(button(page, "Find a guide")).toBeVisible();
  await expect(button(page, "Check baggage")).toHaveCount(0);
  await expect(page.getByRole("button", { name: /^Move / })).toHaveCount(0);
  expect(server.pages).toEqual([
    { filter: null, offset: 0 },
    { filter: query, offset: 0 },
    { filter: query, offset: 1 },
  ]);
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

test("shows the server message and selects its Unicode span in a shared invalid link", async ({
  page,
}) => {
  await serve(page);
  await page.goto(url("table", invalid));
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
  await page.goto(url("board", query));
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

test("saves Roadmap date changes while a filter is active", async ({ page }) => {
  const server = await serve(page);
  await page.clock.setFixedTime(new Date("2026-03-25T12:00:00Z"));
  await page.route(`${projectPath}/tasks/${task.id}`, (route) => {
    const request = route.request();
    expect(request.method()).toBe("PATCH");
    expect(request.headers()["if-match"]).toBe('"12"');
    expect(request.postDataJSON()).toEqual({ end: "2026-03-26" });
    server.current = { ...task, end: "2026-03-26", revision: "13" };
    return route.fulfill({ json: { data: server.current } });
  });
  await page.goto(url("roadmap", query));
  const due = button(page, `Change due date for ${task.title}`);
  await due.press("ArrowRight");
  await expect(page.getByRole("button", { name: /^Open Book train/ })).toHaveAccessibleName(
    /26 Mar/
  );
  await expect(input(page)).toHaveValue(query);
  expect(server.pages.map((page) => page.filter)).toEqual([query, query, query, query]);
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
