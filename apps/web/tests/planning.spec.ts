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

const taskPath = `${projectPath}/tasks/${task.id}`;

test("edits a task by keyboard, reloads completion and clears dates on a phone", async ({
  page,
}) => {
  let current = task;
  const writes: object[] = [];
  await page.route(`${projectPath}/tasks?*`, (route) => route.fulfill(list([current])));
  await page.route(taskPath, (route) => {
    const request = route.request();
    expect(request.method()).toBe("PATCH");
    expect(request.headers()["if-match"]).toEqual(`"${current.revision}"`);
    expect(request.headers()["x-milestones-csrf"]).toBe("1");
    writes.push(request.postDataJSON());
    current = { ...current, ...request.postDataJSON(), revision: "9007199254740993" };
    return route.fulfill({ json: { data: current } });
  });
  await page.goto(view);
  const opener = button(page, task.title);
  await opener.focus();
  await page.keyboard.press("Enter");
  const dialog = page.getByRole("dialog", { name: "Task Details" });
  const title = dialog.getByLabel("Task title");
  await title.fill("h?");
  await title.press("h");
  await title.press("Shift+?");
  await expect(page).toHaveURL(new RegExp(`${view}$`));
  await page.keyboard.press("Escape");
  await expect(opener).toBeFocused();
  await opener.click();
  await expect(title).toHaveValue(task.title);
  expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
  const save = button(page, "Save Changes");
  await expect(save).toBeDisabled();
  await title.fill("   ");
  await save.click();
  await expect(dialog.getByRole("alert")).toContainText("title");
  await title.fill("  Check tickets  ");
  await dialog.getByLabel("Status").selectOption("done");
  await dialog.getByLabel("Priority").selectOption("urgent");
  await dialog.getByLabel("Start").fill("2026-06-04");
  await dialog.getByLabel("Due").fill("2026-06-03");
  await save.click();
  await expect(dialog.getByRole("alert")).toContainText("Due date");
  expect(writes).toEqual([]);
  await dialog.getByLabel("Due").fill("2026-06-05");
  await save.click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByRole("progressbar", { name: "1 of 1 complete" })).toBeVisible();
  await expect(page.getByText("5 Jun")).toBeVisible();
  expect(writes).toEqual([
    {
      title: "Check tickets",
      status: "done",
      priority: "urgent",
      start: "2026-06-04",
      end: "2026-06-05",
    },
  ]);
  await page.setViewportSize({ width: 390, height: 844 });
  await page.reload();
  await button(page, "Check tickets").click();
  await expect(dialog.getByLabel("Priority")).toHaveValue("urgent");
  await expect(dialog.getByLabel("Start")).toHaveValue("2026-06-04");
  await expect(dialog.getByLabel("Due")).toHaveValue("2026-06-05");
  const sheet = await dialog.boundingBox();
  expect(sheet?.width).toBe(390);
  expect((sheet?.y ?? 0) + (sheet?.height ?? 0)).toBe(844);
  expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
  await dialog.getByLabel("Start").fill("");
  await dialog.getByLabel("Due").fill("");
  await save.click();
  await expect(page.getByText("—")).toBeVisible();
  expect(writes[1]).toEqual({ start: null, end: null });
});

test("keeps only local edits across a conflict, failed refresh and explicit review", async ({
  page,
}) => {
  let current = task;
  let unavailable = false;
  const writes: object[] = [];
  await page.route(`${projectPath}/tasks?*`, (route) =>
    route.fulfill(unavailable ? { status: 503 } : list([current]))
  );
  await page.route(taskPath, (route) => {
    const request = route.request();
    writes.push({ revision: request.headers()["if-match"], patch: request.postDataJSON() });
    if (writes.length === 1) {
      current = {
        ...task,
        revision: "19",
        title: "Buy tickets",
        priority: "urgent",
        status: "inProgress",
        start: "2026-06-01",
      };
      return route.fulfill({ status: 412 });
    }
    current = { ...current, ...request.postDataJSON(), revision: "20" };
    return route.fulfill({ json: { data: current } });
  });
  await page.goto(view);
  await button(page, task.title).click();
  const dialog = page.getByRole("dialog");
  const title = dialog.getByLabel("Task title");
  await title.fill("Check tickets");
  await dialog.getByLabel("Due").fill("2026-06-02");
  await button(page, "Save Changes").click();
  await expect(dialog.getByRole("alert")).toContainText("task changed");
  await expect(title).toHaveValue("Check tickets");
  unavailable = true;
  const refresh = dialog.getByRole("button", { name: "Refresh", exact: true });
  await refresh.click();
  await expect(dialog.getByRole("alert")).toContainText("Couldn’t refresh");
  await expect(title).toHaveValue("Check tickets");
  unavailable = false;
  await refresh.click();
  await expect(dialog.getByRole("status")).toContainText("Buy tickets");
  await expect(title).toHaveValue("Check tickets");
  await expect(dialog.getByLabel("Due")).toHaveValue("2026-06-02");
  await expect(dialog.getByLabel("Start")).toHaveValue("2026-06-01");
  await expect(dialog.getByLabel("Priority")).toHaveValue("urgent");
  await expect(dialog.getByLabel("Status")).toHaveValue("inProgress");
  const patch = { title: "Check tickets", end: "2026-06-02" };
  expect(writes).toEqual([{ revision: '"12"', patch }]);
  await button(page, "Save Changes").click();
  await expect(button(page, "Check tickets")).toBeVisible();
  expect(writes).toEqual([
    { revision: '"12"', patch },
    { revision: '"19"', patch },
  ]);
});

test("an archived project stays read-only after refreshing a stale task", async ({ page }) => {
  await page.route(`${projectPath}/tasks?*`, (route) => route.fulfill(list([task])));
  await page.route(taskPath, (route) => route.fulfill({ status: 412 }));
  await page.goto(view);
  await button(page, task.title).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Status").selectOption("done");
  await button(page, "Save Changes").click();
  await page.route("**/web/api/v1/projects?*", (route) =>
    route.fulfill(
      list(route.request().url().includes("archived=true") ? [{ ...project, archived: true }] : [])
    )
  );
  await dialog.getByRole("button", { name: "Refresh" }).click();
  await expect(dialog.getByRole("alert")).toContainText("no longer available");
  await expect(dialog.getByLabel("Status")).toHaveValue("done");
  await expect(button(page, "Save Changes")).toBeDisabled();
  await button(page, "Cancel").click();
  await expect(page.getByText(task.title)).toBeVisible();
  await expect(button(page, task.title)).toHaveCount(0);
  await expect(button(page, "New Task")).toHaveCount(0);
});

test("a rejected write drops the draft before rechecking the account", async ({ page }) => {
  await page.route(`${projectPath}/tasks?*`, (route) => route.fulfill(list([task])));
  await page.route(taskPath, (route) => route.fulfill({ status: 403 }));
  await page.goto(view);
  await button(page, task.title).click();
  await page.getByLabel("Task title").fill("Private draft");
  const check = Promise.withResolvers<void>();
  await page.route("**/web/api/auth/me", async (route) => {
    await check.promise;
    await route.fulfill({ json: { data: user } });
  });
  await button(page, "Save Changes").click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(page.getByText(task.title)).toHaveCount(0);
  check.resolve();
  await button(page, "Try Again").click();
  await expect(button(page, task.title)).toBeVisible();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  expect(await page.evaluate(() => [localStorage.length, sessionStorage.length])).toEqual([0, 0]);
});

test("an unconfirmed save waits for refresh before showing the saved result", async ({ page }) => {
  let current = task;
  let writes = 0;
  const release = Promise.withResolvers<void>();
  await page.route(`${projectPath}/tasks?*`, (route) => route.fulfill(list([current])));
  await page.route(taskPath, async (route) => {
    writes++;
    await release.promise;
    current = { ...task, priority: "high", revision: "13" };
    await route.abort();
  });
  await page.goto(view);
  await button(page, task.title).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Priority").selectOption("high");
  await button(page, "Save Changes").click();
  await expect(button(page, "Saving…")).toBeDisabled();
  await page.keyboard.press("Escape");
  await expect(dialog).toBeVisible();
  release.resolve();
  await expect(dialog.getByRole("alert")).toContainText("Couldn’t confirm");
  await dialog.getByRole("button", { name: "Refresh" }).click();
  await expect(dialog.getByRole("status")).toContainText("already saved");
  await expect(button(page, "Save Changes")).toBeDisabled();
  expect(writes).toBe(1);
});

test("rejects tasks outside the selected project and subtasks in a project response", async ({
  page,
}) => {
  const other = "01994860-38b2-7123-8316-78234be12234";
  await page.route(`${projectPath}/tasks?*`, (route) =>
    route.fulfill(list([{ ...task, projectId: other }]))
  );
  await page.goto(view);
  await expect(page.getByRole("alert")).toContainText("Couldn’t load");
  await expect(page.getByText(task.title)).toHaveCount(0);
  await page.route(`${projectPath}/tasks?*`, (route) =>
    route.fulfill(list([{ ...task, parentTaskId: other }]))
  );
  await button(page, "Try Again").click();
  await expect(page.getByRole("alert")).toContainText("Couldn’t load");
  await expect(page.getByText(task.title)).toHaveCount(0);
});
