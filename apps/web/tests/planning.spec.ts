import AxeBuilder from "@axe-core/playwright";
import type { GoalDto, ProjectDto, TaskDto } from "@milestones/contracts";
import { expect, type Page, test } from "@playwright/test";

const date = "2026-03-25T00:00:00Z";
const record = { createdAt: date, updatedAt: date, revision: "12", description: "" };
const user = {
  id: "01994860-38b2-7123-8316-78234be12230",
  username: "casey",
  displayName: "Casey Chen",
  role: "administrator",
  pending: false,
  disabled: false,
  createdAt: date,
  updatedAt: date,
};
const goal: GoalDto = {
  ...record,
  id: "01994860-38b2-7123-8316-78234be12231",
  order: 0,
  icon: "",
  color: null,
  title: "Visit Portugal",
};
const project: ProjectDto = {
  ...record,
  id: "01994860-38b2-7123-8316-78234be12232",
  icon: "",
  color: null,
  goalId: goal.id,
  title: "Lisbon",
  start: null,
  end: null,
  status: "open",
  archived: false,
  readme: "",
};
const task: TaskDto = {
  ...record,
  id: "01994860-38b2-7123-8316-78234be12233",
  projectId: project.id,
  parentTaskId: null,
  title: "Book train",
  start: null,
  end: null,
  estimate: null,
  trackedMinutes: null,
  order: 0,
  priority: "medium",
  status: "todo",
};
const projectPath = `/web/api/v1/projects/${project.id}`;
const view = `/#/projects/${project.id}/plan`;
const list = (items: object[]) => ({ json: { items, total: items.length } });
const button = (page: Page, name: string) => page.getByRole("button", { name, exact: true });

async function create(page: Page, kind: string, title: string) {
  await button(page, `New ${kind}`).click();
  await page.getByLabel(`${kind} Name`).fill(title);
  await button(page, `Create ${kind}`).click();
}

test.beforeEach(async ({ page }) => {
  await page.route("**/web/api/auth/me", (route) => route.fulfill({ json: { data: user } }));
  await page.route("**/web/api/v1/goals?*", (route) => route.fulfill(list([goal])));
  await page.route("**/web/api/v1/projects?*", (route) =>
    route.fulfill(list(route.request().url().includes("archived=true") ? [] : [project]))
  );
  await page.route(projectPath, (route) =>
    route.fulfill({ headers: { ETag: '"12"' }, json: { data: project } })
  );
  await page.route(`${projectPath}/tasks?*`, (route) => route.fulfill(list([])));
});

test("creates linked items, reopens the project on reload and signs out on a phone", async ({
  page,
}) => {
  const goals: GoalDto[] = [];
  const projects: ProjectDto[] = [];
  const tasks: TaskDto[] = [];
  await page.route("**/web/api/v1/goals**", (route) => {
    if (route.request().method() === "GET") return route.fulfill(list(goals));
    expect(route.request().postDataJSON()).toEqual({ title: goal.title });
    goals.push(goal);
    return route.fulfill({ status: 201, json: { data: goal } });
  });
  await page.route(/\/web\/api\/v1\/projects(?:\?.*)?$/, (route) => {
    if (route.request().method() === "GET")
      return route.fulfill(list(route.request().url().includes("archived=true") ? [] : projects));
    expect(route.request().postDataJSON()).toEqual({ title: project.title, goalId: goal.id });
    projects.push(project);
    return route.fulfill({ status: 201, json: { data: project } });
  });
  await page.route(`${projectPath}/tasks**`, (route) => {
    if (route.request().method() === "GET") return route.fulfill(list(tasks));
    expect(route.request().postDataJSON()).toEqual({ title: task.title });
    expect(route.request().headers()["if-match"]).toBe('"12"');
    tasks.push(task);
    return route.fulfill({ status: 201, json: { data: task } });
  });
  await page.goto("/");
  await expect(page.getByText("No goals yet")).toBeVisible();
  await expect(page.getByText("Jane Doe")).toHaveCount(0);
  await create(page, "Goal", goal.title);
  await expect(page.getByRole("heading", { name: goal.title })).toBeVisible();
  await create(page, "Project", project.title);
  await expect(page.getByRole("heading", { name: project.title })).toBeVisible();
  await create(page, "Task", task.title);
  await expect(page.getByText(task.title)).toBeVisible();
  await page.reload();
  await expect(page.getByText(task.title)).toBeVisible();
  expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
  await page.setViewportSize({ width: 390, height: 844 });
  await button(page, "Open goals and projects").click();
  await page.getByRole("link", { name: "Home" }).click();
  await expect(page.getByRole("link", { name: /^Visit Portugal/ })).toBeVisible();
  expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
  const menu = button(page, "Casey Chen menu");
  await menu.click();
  await button(page, "Settings").click();
  await page.getByLabel("Theme").selectOption("Dark");
  await button(page, "Done").click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "Dark");
  await menu.click();
  await button(page, "Help").click();
  await expect(page.getByRole("heading", { name: "Keyboard Shortcuts" })).toBeVisible();
  await page.keyboard.press("Escape");
  await menu.click();
  await page.route("**/web/api/auth/me", (route) => route.fulfill({ status: 401 }));
  await page.route("**/web/api/auth/logout", (route) => route.fulfill({ status: 204 }));
  await page.route("**/web/api/auth/setup", (route) =>
    route.fulfill({
      json: {
        data: {
          needsSetup: false,
          registration: "off",
          methods: ["password"],
          passwordRecovery: false,
        },
      },
    })
  );
  await button(page, "Sign Out").click();
  await expect(page.getByRole("heading", { name: "Sign In" })).toBeVisible();
  await expect(page.getByText(goal.title)).toHaveCount(0);
  await expect(page.locator("html")).not.toHaveAttribute("data-theme", "Dark");
  expect(await page.evaluate(() => [localStorage.length, sessionStorage.length])).toEqual([0, 0]);
});

test("keeps unassigned projects visible, pages through tasks and never replays a stale write", async ({
  page,
}) => {
  let writes = 0;
  const offsets: number[] = [];
  let changed = false;
  await page.route("**/web/api/v1/projects?*", (route) =>
    route.fulfill(
      list(route.request().url().includes("archived=true") ? [] : [{ ...project, goalId: null }])
    )
  );
  await page.route(`${projectPath}/tasks?*`, (route) => {
    const offset = Number(new URL(route.request().url()).searchParams.get("offset"));
    offsets.push(offset);
    return route.fulfill({
      json: {
        items: [
          offset
            ? { ...task, id: "01994860-38b2-7123-8316-78234be12234", title: "Find a guide" }
            : task,
        ],
        total: changed && offset ? 3 : 2,
      },
    });
  });
  await page.route(`${projectPath}/tasks`, (route) => {
    writes++;
    return route.fulfill({ status: 412 });
  });
  await page.goto("/");
  await page
    .getByRole("main")
    .getByRole("link", { name: /Lisbon/ })
    .click();
  await expect(page.getByText("Find a guide")).toBeVisible();
  expect(offsets).toEqual([0, 1]);
  await create(page, "Task", "New reservation");
  await expect(page.getByRole("alert")).toContainText("workspace changed");
  await expect(button(page, "Create Task")).toBeDisabled();
  changed = true;
  await page.getByRole("dialog").getByRole("button", { name: "Refresh" }).click();
  await expect(page.getByRole("alert")).toContainText("out of date");
  await expect(button(page, "New Task")).toBeDisabled();
  await expect(page.getByText(task.title)).toBeVisible();
  changed = false;
  await button(page, "Try Again").click();
  await expect(button(page, "New Task")).toBeEnabled();
  expect(writes).toEqual(1);
});

test("a planning 401 hides private data before the account recheck completes", async ({ page }) => {
  await page.route(`${projectPath}/tasks?*`, (route) => route.fulfill(list([task])));
  await page.goto(view);
  await expect(page.getByText(task.title)).toBeVisible();
  const check = Promise.withResolvers<void>();
  await page.route("**/web/api/auth/me", async (route) => {
    await check.promise;
    await route.fulfill({ json: { data: { ...user, disabled: true } } });
  });
  await page.route("**/web/api/v1/**", (route) => route.fulfill({ status: 401 }));
  await button(page, "Refresh").click();
  await expect(page.getByText(task.title)).toHaveCount(0);
  await expect(page.getByText(goal.title)).toHaveCount(0);
  check.resolve();
  await expect(page.getByText(/account is disabled/)).toBeVisible();
  await expect(button(page, "New Task")).toHaveCount(0);
});

test("archives are read-only and a new account never inherits the old project", async ({
  page,
}) => {
  await page.route("**/web/api/v1/projects?*", (route) =>
    route.fulfill(
      list(route.request().url().includes("archived=true") ? [{ ...project, archived: true }] : [])
    )
  );
  await page.goto("/");
  await page.getByRole("link", { name: /Lisbon Archived/ }).click();
  await expect(page.getByRole("heading", { name: project.title })).toBeVisible();
  await expect(button(page, "New Task")).toHaveCount(0);
  const next = { ...user, id: "01994860-38b2-7123-8316-78234be12236", displayName: "Robin Li" };
  await page.route("**/web/api/auth/me", (route) => route.fulfill({ json: { data: next } }));
  await page.route("**/web/api/v1/**", (route) => route.fulfill(list([])));
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect(button(page, "Robin Li menu")).toBeVisible();
  await expect(page.getByText("This item could not be found")).toBeVisible();
  await expect(page.getByText(project.title)).toHaveCount(0);
  await expect(page.getByText(goal.title)).toHaveCount(0);
});
