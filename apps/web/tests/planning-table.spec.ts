import AxeBuilder from "@axe-core/playwright";
import type { TaskDto } from "@milestones/contracts";
import { expect, type Page } from "@playwright/test";
import {
  center,
  companion,
  finished,
  initialRevision,
  openPlanning,
  projectUrl,
  setup,
  task,
  viewsPath,
} from "./fixtures/order";
import { openDisplay } from "./fixtures/screen";
import { test } from "./fixtures/test";
import { viewIds } from "./fixtures/views";

const url = `${projectUrl}/${viewIds.table}`;
const tasksPath = `${viewsPath}/${viewIds.table}/tasks`;
const grip = (page: Page, title = task.title) =>
  page.getByRole("button", { name: `Move ${title}`, exact: true });
const titles = (page: Page) => page.locator("[data-task-row] .task-name");

async function drag(page: Page) {
  const start = await center(grip(page));
  const middle = await center(grip(page, companion.title));
  await page.mouse.move(start.x, start.y);
  await page.mouse.down();
  await page.mouse.move(middle.x, middle.y + 8, { steps: 6 });
  await expect(page.locator('[data-before="true"]')).toContainText(finished.title);
}

test("Table uses the entire mixed-status sequence, keeps editor clicks and reloads saved order", async ({
  page,
}) => {
  test.setTimeout(60_000);
  const server = await setup(page, "table");
  await page.goto(url);
  await drag(page);
  await page.mouse.up();
  await expect(titles(page)).toHaveText([companion.title, task.title, finished.title]);
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await grip(page).press("ArrowDown");
  await expect(titles(page)).toHaveText([companion.title, finished.title, task.title]);
  await expect(grip(page)).toBeFocused();
  await grip(page).press("ArrowDown");
  expect(server.writes).toEqual([
    {
      ifMatch: `"${initialRevision}"`,
      input: { taskRevision: "12", previousId: companion.id, nextId: finished.id },
    },
    {
      ifMatch: '"9007199254740994"',
      input: { taskRevision: "12", previousId: finished.id, nextId: null },
    },
  ]);
  await page.reload();
  await expect(titles(page)).toHaveText([companion.title, finished.title, task.title]);
  await grip(page).click();
  await page.getByRole("button", { name: "Move Up", exact: true }).click();
  await expect(titles(page)).toHaveText([companion.title, task.title, finished.title]);
  await expect(grip(page)).toBeEnabled();
  await grip(page).press("ArrowUp");
  await expect(titles(page)).toHaveText([task.title, companion.title, finished.title]);
  expect(server.writes.at(-1)).toEqual({
    ifMatch: '"9007199254740996"',
    input: { taskRevision: "12", previousId: null, nextId: companion.id },
  });
  const audit = await new AxeBuilder({ page }).include(".project-table").analyze();
  expect(audit.violations).toEqual([]);
  await page.getByRole("button", { name: task.title, exact: true }).click();
  await expect(page.getByRole("dialog").getByLabel("Task title")).toHaveValue(task.title);
  expect(server.writes).toHaveLength(4);
});

test("groups Table rows by status or priority and keeps the choice in the view URL", async ({
  page,
}) => {
  const server = await setup(page, "table");
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(url);
  const group = page.getByLabel("Group Rows By");
  await openDisplay(page);
  await group.selectOption("status");
  await expect(page).toHaveURL(/\?group=status$/);
  await expect(titles(page)).toHaveText([task.title, companion.title, finished.title]);
  await expect(grip(page)).toHaveCount(0);

  const done = page.getByRole("button", { name: "Done 1 task", exact: true });
  await done.press("Enter");
  await expect(done).toHaveAttribute("aria-expanded", "false");
  await expect(titles(page)).toHaveText([task.title, companion.title]);
  await page.getByRole("button", { name: "Select Tasks", exact: true }).click();
  await expect(page.getByRole("checkbox", { name: `Select ${finished.title}` })).toBeVisible();
  await page.getByRole("button", { name: "Cancel Selection", exact: true }).click();
  await expect(done).toHaveAttribute("aria-expanded", "false");

  await openDisplay(page);
  await group.selectOption("priority");
  await expect(page.getByRole("button", { name: "Medium 3 tasks", exact: true })).toBeVisible();
  await page.reload();
  await expect(group).toHaveValue("priority");
  await expect(titles(page)).toHaveText([task.title, companion.title, finished.title]);
  expect(await page.evaluate(() => document.documentElement.scrollWidth - innerWidth)).toBe(0);
  await openDisplay(page);
  await group.selectOption("");
  await expect(grip(page)).toBeVisible();
  expect(server.writes).toEqual([]);
});

test("uses the saved Table grouping on a fresh visit and allows a URL override", async ({
  page,
}) => {
  const server = await setup(page, "table");
  server.tableGrouping = "status";
  await page.goto(url);
  const group = page.getByLabel("Group Rows By");
  await expect(group).toHaveValue("status");
  await expect(page.getByRole("button", { name: "Done 1 task", exact: true })).toBeVisible();
  await openDisplay(page);
  await group.selectOption("");
  await expect(page).toHaveURL(/\?group=none$/);
  await expect(grip(page)).toBeVisible();
  await page.reload();
  await expect(group).toHaveValue("");
  await openDisplay(page);
  await group.selectOption("status");
  await expect(page).not.toHaveURL(/group=/);
  await expect(grip(page)).toHaveCount(0);
});

for (const width of [1280, 390]) {
  test(`large sorted Table defers offscreen layout and keeps keyboard focus at ${width}px`, async ({
    page,
  }) => {
    test.setTimeout(120_000);
    const server = await setup(page, "table");
    server.sort = [{ field: "title", direction: "asc" }];
    const rows: TaskDto[] = Array.from({ length: 500 }, (_, index) => ({
      ...task,
      id: `01994860-38b2-7123-8316-${index.toString(16).padStart(12, "0")}`,
      title: `Planning task ${String(index + 1).padStart(3, "0")}${index % 10 === 0 ? " with a long title that wraps on a narrow screen" : ""}`,
      order: index,
    }));
    await page.route(`${tasksPath}?*`, (route) => {
      const query = new URL(route.request().url()).searchParams;
      const offset = Number(query.get("offset"));
      const limit = Number(query.get("limit"));
      return route.fulfill({
        headers: { "X-View-Revision": server.revision },
        json: { items: rows.slice(offset, offset + limit), total: rows.length },
      });
    });
    await page.setViewportSize({ width, height: 844 });
    const lastPage = () =>
      page.waitForResponse((response) => {
        const { pathname, searchParams } = new URL(response.url());
        const offset = Number(searchParams.get("offset"));
        const limit = Number(searchParams.get("limit"));
        return pathname === tasksPath && offset + limit >= rows.length;
      });
    const [opened] = await Promise.all([lastPage(), openPlanning(page, () => page.goto(url))]);
    expect(opened.ok()).toBe(true);
    const table = page.locator(".project-table");
    const cells = table.locator("[data-task-row] > .task-cell");
    const skipped = () =>
      cells.evaluateAll(
        (items) =>
          items.filter((item) => !item.checkVisibility({ contentVisibilityAuto: true })).length
      );
    await expect(table).toHaveAttribute("data-defer-offscreen", "");
    await expect(cells).toHaveCount(500);
    await expect.poll(skipped).toBeGreaterThan(350);
    await page.evaluate(() => window.scrollTo(0, document.documentElement.scrollHeight / 2));
    await expect.poll(() => page.evaluate(() => window.scrollY)).toBeGreaterThan(1000);
    await expect.poll(skipped).toBeGreaterThan(350);
    expect(await page.evaluate(() => document.documentElement.scrollWidth - innerWidth)).toBe(0);

    const far = page.getByRole("button", { name: "Planning task 479", exact: true });
    const fields = page.getByRole("button", {
      name: "Edit Fields for Planning task 479",
      exact: true,
    });
    const subtasks = page.getByRole("button", {
      name: "Expand subtasks for Planning task 479",
      exact: true,
    });
    const priority = page.getByRole("button", { name: /Edit Priority for Planning task 479$/ });
    const status = page.getByRole("button", { name: /Edit Status for Planning task 479$/ });
    const next = page.getByRole("button", { name: "Planning task 480", exact: true });
    await far.focus();
    await page.keyboard.press("Tab");
    await expect(fields).toBeFocused();
    await page.keyboard.press("Tab");
    await expect(subtasks).toBeFocused();
    await page.keyboard.press("Tab");
    await expect(priority).toBeFocused();
    await page.keyboard.press("Tab");
    await expect(status).toBeFocused();
    await page.keyboard.press("Tab");
    await expect(next).toBeFocused();
    await page.keyboard.press("Shift+Tab");
    await expect(status).toBeFocused();
    await page.keyboard.press("Shift+Tab");
    await expect(priority).toBeFocused();
    await page.keyboard.press("Shift+Tab");
    await expect(subtasks).toBeFocused();
    await page.keyboard.press("Shift+Tab");
    await expect(fields).toBeFocused();
    await page.keyboard.press("Shift+Tab");
    await expect(far).toBeFocused();
    await page.keyboard.press("Enter");
    const dialog = page.getByRole("dialog", { name: "Task Details" });
    await expect(dialog.getByLabel("Task title")).toHaveValue("Planning task 479");
    await page.keyboard.press("Escape");
    await expect(dialog).toHaveCount(0);
    await expect(far).toBeFocused();

    server.sort = [];
    const refreshed = lastPage();
    await page.getByRole("button", { name: "Refresh", exact: true }).click();
    expect((await refreshed).ok()).toBe(true);
    await expect(grip(page, "Planning task 479")).toBeEnabled();
    await expect(page.locator(".project-table[data-defer-offscreen]")).toHaveCount(0);
    await expect.poll(skipped).toBe(0);
    expect(server.writes).toEqual([]);
  });
}

test("cancel, same slot, boundary and off-table gestures have no write", async ({ page }) => {
  const server = await setup(page, "table");
  await page.goto(url);
  await grip(page).press("ArrowUp");
  await drag(page);
  await page.keyboard.press("Escape");
  await page.mouse.up();
  await expect(page.locator(".drag-preview")).toHaveCount(0);
  const start = await center(grip(page));
  const second = await center(grip(page, companion.title));
  for (const point of [
    { x: second.x, y: second.y - 8 },
    { x: 1, y: 1 },
  ]) {
    await page.mouse.move(start.x, start.y);
    await page.mouse.down();
    await page.mouse.move(point.x, point.y, { steps: 4 });
    await page.mouse.up();
  }
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(page.locator(".row-moves")).toHaveCount(0);
  expect(server.writes).toEqual([]);
});

test("drag retains the original task and view revisions, refresh waits for a new move", async ({
  page,
}) => {
  const server = await setup(page, "table");
  await page.goto(url);
  await drag(page);
  server.revision = "9007199254741000";
  server.task = { ...server.task, revision: "13", title: "Reschedule train" };
  const refreshed = page.waitForResponse((response) =>
    response.url().includes(`${viewsPath}/${viewIds.table}/tasks?`)
  );
  await page
    .getByRole("button", { name: "Refresh", exact: true })
    .evaluate((element: HTMLButtonElement) => element.click());
  await refreshed;
  const next = grip(page, server.task.title);
  await expect(next).toBeEnabled();
  await page.mouse.up();
  await expect(page.getByRole("alert")).toContainText("The table changed");
  await expect(next).toBeDisabled();
  await page.getByRole("button", { name: "Refresh Table" }).click();
  await expect(next).toBeEnabled();
  expect(server.writes).toEqual([
    {
      ifMatch: `"${initialRevision}"`,
      input: { taskRevision: "12", previousId: companion.id, nextId: finished.id },
    },
  ]);
  await next.press("ArrowDown");
  await expect(titles(page)).toHaveText([companion.title, server.task.title, finished.title]);
  expect(server.writes).toHaveLength(2);
  expect(server.writes[1]).toEqual({
    ifMatch: '"9007199254741000"',
    input: { taskRevision: "13", previousId: companion.id, nextId: finished.id },
  });
});

test.describe("phone Table", () => {
  test.use({ isMobile: true, hasTouch: true, viewport: { width: 390, height: 844 } });
  test("drag only on the grip, touch cancellation, archived read-only", async ({
    page,
    context,
  }) => {
    const server = await setup(page, "table");
    const session = await context.newCDPSession(page);
    await page.goto(url);
    const start = await center(grip(page));
    const end = await center(grip(page, finished.title));
    await expect(grip(page)).toHaveCSS("touch-action", "none");
    await expect(titles(page).first()).toHaveCSS("touch-action", "auto");
    await expect(grip(page)).toHaveCSS("min-width", "44px");
    for (const type of ["touchCancel", "touchEnd"] as const) {
      await session.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [start] });
      await session.send("Input.dispatchTouchEvent", {
        type: "touchMove",
        touchPoints: [{ x: end.x, y: end.y + 8 }],
      });
      await expect(page.locator('[data-after="true"]')).toContainText(finished.title);
      await session.send("Input.dispatchTouchEvent", { type, touchPoints: [] });
      await expect(page.locator(".drag-preview")).toHaveCount(0);
      if (type === "touchCancel") expect(server.writes).toEqual([]);
    }
    await expect(titles(page)).toHaveText([companion.title, finished.title, task.title]);
    expect(server.writes).toEqual([
      {
        ifMatch: `"${initialRevision}"`,
        input: { taskRevision: "12", previousId: finished.id, nextId: null },
      },
    ]);
    server.archived = true;
    await page.reload();
    await expect(page.getByText("Archived", { exact: true })).toBeVisible();
    await expect(page.locator("[data-task-row]").last()).toContainText(task.title);
    await expect(page.locator("[data-task-row] button")).toHaveCount(0);
  });
});
