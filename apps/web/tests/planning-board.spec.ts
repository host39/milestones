import { expect, type Page } from "@playwright/test";
import {
  center,
  companion,
  initialRevision,
  openPlanning,
  projectUrl,
  setup,
  task,
  viewsPath,
} from "./fixtures/order";
import { test } from "./fixtures/test";
import { viewIds } from "./fixtures/views";

const url = `${projectUrl}/${viewIds.board}`;
const boardPath = `${viewsPath}/${viewIds.board}`;

function lane(page: Page, name: string) {
  return page.getByRole("region", { name, exact: true });
}

test("persists anchored moves and keeps manual order scoped to one view", async ({ page }) => {
  const server = await setup(page);
  await openPlanning(page, () => page.goto(url));
  await expect(page.getByRole("link", { name: "Board" })).toHaveAttribute("aria-current", "page");
  const todo = lane(page, "Todo");
  const progress = lane(page, "In Progress");
  const start = await center(todo.getByRole("button", { name: task.title, exact: true }));
  const target = await center(progress.getByRole("heading"));
  await page.mouse.move(start.x, start.y);
  await page.mouse.down();
  await page.mouse.move(target.x, target.y, { steps: 8 });
  await page.mouse.up();

  const grip = progress.getByRole("button", { name: `Move ${task.title}` });
  await expect(grip).toBeVisible();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(progress.locator("[data-board-card]").first()).toHaveAttribute(
    "data-board-card",
    task.id
  );
  await grip.press("ArrowDown");
  await expect(progress.locator("[data-board-card]").last()).toHaveAttribute(
    "data-board-card",
    task.id
  );
  expect(server.writes).toEqual([
    {
      ifMatch: `"${initialRevision}"`,
      input: { taskRevision: "12", previousId: null, nextId: companion.id, status: "inProgress" },
    },
    {
      ifMatch: '"9007199254740994"',
      input: { taskRevision: "13", previousId: companion.id, nextId: null },
    },
  ]);

  await openPlanning(page, () => page.reload());
  await expect(progress.locator("[data-board-card]").last()).toHaveAttribute(
    "data-board-card",
    task.id
  );
  await page.getByRole("link", { name: "Table" }).click();
  const firstRow = page
    .locator(".dashboard-row")
    .filter({ has: page.getByRole("button") })
    .first();
  await expect(firstRow).toContainText(task.title);
  await expect(firstRow).toContainText("In Progress");
});

test("requires a fresh placement when the view and task change after drag starts", async ({
  page,
}) => {
  const server = await setup(page);
  await openPlanning(page, () => page.goto(url));
  const start = await center(
    lane(page, "Todo").getByRole("button", { name: task.title, exact: true })
  );
  const target = await center(lane(page, "In Progress").getByRole("heading"));
  await page.mouse.move(start.x, start.y);
  await page.mouse.down();
  await page.mouse.move(target.x, target.y, { steps: 8 });
  server.task = { ...server.task, title: "Book morning train", revision: "13" };
  server.revision = "9007199254741001";
  const refreshed = page.waitForResponse((response) =>
    response.url().includes(`${boardPath}/tasks?`)
  );
  const refresh = page.getByRole("button", { name: "Refresh", exact: true });
  await refresh.evaluate((element: HTMLButtonElement) => element.click());
  await refreshed;
  await expect(refresh).toBeEnabled();
  await page.mouse.up();

  await expect(page.getByRole("alert")).toContainText("The board changed");
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await page.getByRole("button", { name: "Refresh Board" }).click();
  const grip = lane(page, "Todo").getByRole("button", { name: "Move Book morning train" });
  await expect(grip).toBeEnabled();
  expect(server.writes).toEqual([
    {
      ifMatch: `"${initialRevision}"`,
      input: { taskRevision: "12", previousId: null, nextId: companion.id, status: "inProgress" },
    },
  ]);
  await grip.press("ArrowRight");
  await expect(
    lane(page, "In Progress").getByRole("button", { name: "Book morning train", exact: true })
  ).toBeVisible();
  expect(server.writes).toEqual([
    {
      ifMatch: `"${initialRevision}"`,
      input: { taskRevision: "12", previousId: null, nextId: companion.id, status: "inProgress" },
    },
    {
      ifMatch: '"9007199254741001"',
      input: { taskRevision: "13", previousId: companion.id, nextId: null, status: "inProgress" },
    },
  ]);
});

test("does not submit a same-slot drop or an escaped gesture", async ({ page }) => {
  const server = await setup(page);
  await openPlanning(page, () => page.goto(url));
  const card = lane(page, "Todo").getByRole("button", { name: task.title, exact: true });
  const start = await center(card);
  const target = await center(lane(page, "In Progress").getByRole("heading"));
  await page.mouse.move(start.x, start.y);
  await page.mouse.down();
  await page.mouse.move(start.x + 10, start.y, { steps: 4 });
  await page.mouse.up();
  await expect(page.locator(".drag-preview")).toHaveCount(0);

  await page.mouse.move(start.x, start.y);
  await page.mouse.down();
  await page.mouse.move(target.x, target.y, { steps: 8 });
  await expect(page.locator(".drag-preview")).toBeVisible();
  await page.keyboard.press("Escape");
  await page.mouse.up();
  await expect(page.locator(".drag-preview")).toHaveCount(0);
  await expect(page.getByRole("dialog")).toHaveCount(0);
  expect(server.writes).toEqual([]);
});

test("requires the ordered page and view metadata to agree on revision", async ({ page }) => {
  const server = await setup(page);
  server.orderedRevision = "1";
  await openPlanning(page, () => page.goto(url));
  await expect(page.getByRole("alert")).toContainText("Couldn’t load your workspace");
  await expect(page.getByText(task.title)).toHaveCount(0);
  server.orderedRevision = undefined;
  await page.getByRole("button", { name: "Try Again" }).click();
  await expect(
    lane(page, "Todo").getByRole("button", { name: task.title, exact: true })
  ).toBeVisible();
  expect(server.writes).toEqual([]);
});

test.describe("phone Board", () => {
  test.use({ isMobile: true, hasTouch: true, viewport: { width: 390, height: 844 } });

  test("opens on tap and moves by holding the card itself", async ({ page, context }) => {
    const server = await setup(page);
    await openPlanning(page, () => page.goto(url));
    const card = lane(page, "Todo").getByRole("button", { name: task.title, exact: true });
    const dialog = page.getByRole("dialog", { name: "Task Details" });
    await card.tap();
    await expect(dialog).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(dialog).toHaveCount(0);

    const session = await context.newCDPSession(page);
    const source = await center(card);
    const frame = await page.locator(".board").boundingBox();
    if (!frame) throw new Error("Missing Board");
    const progress = lane(page, "In Progress");
    await session.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [source] });
    await expect(page.locator(".drag-preview")).toHaveText(task.title);
    await session.send("Input.dispatchTouchEvent", {
      type: "touchMove",
      touchPoints: [{ x: frame.x + frame.width - 12, y: source.y }],
    });
    const destination = progress.locator(`[data-board-card="${companion.id}"]`);
    await expect
      .poll(async () => {
        // The held contact can scroll past the destination before this poll runs.
        // Steer back toward it and leave the edge as soon as the card is reachable.
        const target = await destination.boundingBox();
        if (!target) throw new Error("Missing destination card");
        const x = target.x + target.width / 2;
        const left = frame.x + 12;
        const right = frame.x + frame.width - 12;
        const point = { x: Math.max(left, Math.min(right, x)), y: target.y + target.height / 4 };
        await session.send("Input.dispatchTouchEvent", {
          type: "touchMove",
          touchPoints: [point],
        });
        return x === point.x && (await destination.getAttribute("data-before")) === "true";
      })
      .toBe(true);
    await expect(progress.getByRole("heading")).toBeInViewport({ ratio: 0.9 });
    await expect(destination).toBeInViewport({ ratio: 0.9 });
    await session.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    await expect(progress.getByRole("button", { name: task.title, exact: true })).toBeInViewport();
    await expect(dialog).toHaveCount(0);
    expect(server.writes).toEqual([
      {
        ifMatch: `"${initialRevision}"`,
        input: { taskRevision: "12", previousId: null, nextId: companion.id, status: "inProgress" },
      },
    ]);
  });

  test("touch drags a card and leaves archived boards read-only", async ({ page, context }) => {
    const server = await setup(page);
    const session = await context.newCDPSession(page);
    await openPlanning(page, () => page.goto(url));
    const grip = lane(page, "Todo").getByRole("button", { name: `Move ${task.title}` });
    const source = await center(grip);
    const board = page.locator(".board");
    const frame = await board.boundingBox();
    if (!frame) throw new Error("Expected the phone board");
    await session.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [source] });
    await session.send("Input.dispatchTouchEvent", {
      type: "touchMove",
      touchPoints: [{ x: frame.x + frame.width - 8, y: source.y }],
    });
    await expect.poll(() => board.evaluate((element) => element.scrollLeft)).toBeGreaterThan(0);
    const progress = lane(page, "In Progress");
    await session.send("Input.dispatchTouchEvent", {
      type: "touchMove",
      touchPoints: [await center(progress.getByRole("heading"))],
    });
    await session.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    await expect(progress.getByRole("button", { name: task.title, exact: true })).toBeInViewport();
    expect(server.writes).toEqual([
      {
        ifMatch: `"${initialRevision}"`,
        input: { taskRevision: "12", previousId: null, nextId: companion.id, status: "inProgress" },
      },
    ]);

    server.archived = true;
    await openPlanning(page, () => page.reload());
    await expect(page.getByText("Archived", { exact: true })).toBeVisible();
    await expect(progress.getByText(task.title)).toBeVisible();
    await expect(page.getByRole("button", { name: `Move ${task.title}` })).toHaveCount(0);
    await expect(page.getByRole("button", { name: task.title, exact: true })).toHaveCount(0);
  });
});

test("sorted Board moves only across lanes using the task revision", async ({ page }) => {
  const server = await setup(page);
  server.sort = [{ field: "title", direction: "asc" }];
  await openPlanning(page, () => page.goto(url));
  const progress = lane(page, "In Progress");
  const todoGrip = lane(page, "Todo").getByRole("button", { name: `Move ${task.title}` });
  await expect(todoGrip).toBeEnabled();
  const refresh = Promise.withResolvers<void>();
  server.beforeTaskPage = refresh.promise;
  const loading = page.waitForRequest((request) => request.url().includes(`${boardPath}/tasks?`));
  await todoGrip.press("ArrowRight");
  await loading;
  await expect(todoGrip).toBeFocused();
  const grip = progress.getByRole("button", { name: `Move ${task.title}` });
  await expect(grip).toHaveCount(0);
  refresh.resolve();
  await expect(grip).toBeFocused();
  await grip.press("ArrowDown");
  await expect(progress.locator("[data-board-card]").first()).toHaveAttribute(
    "data-board-card",
    task.id
  );
  const card = progress.getByRole("button", { name: task.title, exact: true });
  const source = await center(card);
  const sameLane = await center(
    progress.getByRole("button", { name: companion.title, exact: true })
  );
  await page.mouse.move(source.x, source.y);
  await page.mouse.down();
  await page.mouse.move(sameLane.x, sameLane.y, { steps: 6 });
  await expect(progress).toHaveAttribute("data-drop", "false");
  await page.mouse.up();

  const done = lane(page, "Done");
  const target = await center(done.getByRole("heading"));
  await page.mouse.move(source.x, source.y);
  await page.mouse.down();
  await page.mouse.move(target.x, target.y, { steps: 6 });
  await expect(done).toHaveAttribute("data-drop", "true");
  await page.mouse.up();
  await expect(done.getByRole("button", { name: task.title, exact: true })).toBeVisible();
  expect(server.writes).toEqual([]);
  expect(server.statusWrites).toEqual([
    { ifMatch: '"12"', input: { status: "inProgress" } },
    { ifMatch: '"13"', input: { status: "done" } },
  ]);

  await page.goto(`${url}?filter=status%3Adone`);
  await expect(done.getByRole("button", { name: task.title, exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: /^Move / })).toHaveCount(0);
});

test("a delayed Board move preserves focus when the user moves away", async ({ page }) => {
  const server = await setup(page);
  server.sort = [{ field: "title", direction: "asc" }];
  await openPlanning(page, () => page.goto(url));
  const grip = lane(page, "Todo").getByRole("button", { name: `Move ${task.title}` });
  await expect(grip).toBeEnabled();
  const refresh = Promise.withResolvers<void>();
  server.beforeTaskPage = refresh.promise;
  const loading = page.waitForRequest((request) => request.url().includes(`${boardPath}/tasks?`));

  await grip.press("ArrowRight");
  await loading;
  const home = page.getByRole("link", { name: "Home", exact: true });
  await home.focus();
  refresh.resolve();

  const moved = lane(page, "In Progress").getByRole("button", { name: `Move ${task.title}` });
  await expect(moved).toBeEnabled();
  await page.evaluate(
    () =>
      new Promise<void>((resolve) => {
        requestAnimationFrame(() => requestAnimationFrame(() => resolve()));
      })
  );
  await expect(home).toBeFocused();
});

test("a stale sorted lane change retains the intended status for review", async ({ page }) => {
  const server = await setup(page);
  server.sort = [{ field: "title", direction: "asc" }];
  await openPlanning(page, () => page.goto(url));
  const grip = lane(page, "Todo").getByRole("button", { name: `Move ${task.title}` });
  await expect(grip).toBeEnabled();
  server.task = { ...server.task, revision: "13" };
  await grip.press("ArrowRight");
  const editor = page.getByRole("dialog", { name: "Task Details" });
  await expect(editor.getByRole("alert")).toHaveText(
    "The task changed. Refresh to review your edits."
  );
  await editor.getByRole("button", { name: "Refresh" }).click();
  await expect(editor.getByLabel("Status")).toHaveValue("inProgress");
  expect(server.writes).toEqual([]);
  expect(server.statusWrites).toEqual([{ ifMatch: '"12"', input: { status: "inProgress" } }]);
});
