import AxeBuilder from "@axe-core/playwright";
import { expect, type Page, test } from "@playwright/test";
import {
  center,
  companion,
  finished,
  initialRevision,
  projectUrl,
  setup,
  task,
  viewsPath,
} from "./fixtures/order";
import { viewIds } from "./fixtures/views";

const url = `${projectUrl}/${viewIds.table}`;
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
