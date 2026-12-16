import type { MoveTaskRequest, ProjectDto, TaskDto } from "@milestones/contracts";
import { expect, type Locator, type Page, test } from "@playwright/test";
import { projectViews, viewIds } from "./fixtures/views";

const record = {
  revision: "12",
  createdAt: "2026-03-25T00:00:00Z",
  updatedAt: "2026-03-25T00:00:00Z",
};
const project: ProjectDto = {
  ...record,
  id: "01994860-38b2-7123-8316-78234be12232",
  goalId: null,
  title: "Lisbon",
  description: "",
  icon: "",
  color: null,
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
  description: "",
  status: "todo",
  priority: "medium",
  order: 0,
  start: null,
  end: null,
  estimate: null,
  trackedMinutes: null,
};
const companion: TaskDto = {
  ...task,
  id: "01994860-38b2-7123-8316-78234be12234",
  title: "Find a guide",
  status: "inProgress",
};
const url = `/#/projects/${project.id}/views/${viewIds.board}`;
const projectPath = `/web/api/v1/projects/${project.id}`;
const boardPath = `${projectPath}/views/${viewIds.board}`;
const initialRevision = "9007199254740993";

async function setup(page: Page) {
  const server = {
    task: { ...task },
    boardRevision: initialRevision,
    orderedRevision: undefined as string | undefined,
    order: [task.id, companion.id],
    archived: false,
    writes: [] as { ifMatch: string; input: MoveTaskRequest }[],
  };
  await page.route("**/web/api/auth/me", (route) =>
    route.fulfill({
      json: {
        data: {
          ...record,
          id: "01994860-38b2-7123-8316-78234be12230",
          username: "casey",
          displayName: "Casey Chen",
          role: "administrator",
          pending: false,
          disabled: false,
        },
      },
    })
  );
  await page.route("**/web/api/v1/goals?*", (route) =>
    route.fulfill({ json: { items: [], total: 0 } })
  );
  await page.route("**/web/api/v1/projects?*", (route) => {
    const archived = new URL(route.request().url()).searchParams.get("archived") === "true";
    const items = archived === server.archived ? [{ ...project, archived }] : [];
    return route.fulfill({ json: { items, total: items.length } });
  });
  await page.route(`${projectPath}/views/*/tasks?*`, (route) => {
    const board = route.request().url().includes(`${boardPath}/tasks?`);
    const items = board
      ? server.order.map((id) => (id === task.id ? server.task : companion))
      : [server.task, companion];
    const revision = board ? (server.orderedRevision ?? server.boardRevision) : "1";
    return route.fulfill({
      json: { items, total: items.length },
      headers: { "X-View-Revision": revision },
    });
  });
  await page.route(`${projectPath}/views?*`, (route) => {
    const items = projectViews(project.id).map((view) =>
      view.id === viewIds.board ? { ...view, revision: server.boardRevision } : view
    );
    return route.fulfill({ json: { items, total: items.length } });
  });
  await page.route(`${boardPath}/tasks/${task.id}/move`, (route) => {
    const request = route.request();
    expect(request.method()).toBe("POST");
    expect(request.headers()["x-milestones-csrf"]).toBe("1");
    const input: MoveTaskRequest = request.postDataJSON();
    const ifMatch = request.headers()["if-match"];
    server.writes.push({ ifMatch, input });
    if (ifMatch !== `"${server.boardRevision}"` || input.taskRevision !== server.task.revision)
      return route.fulfill({ status: 412 });
    const next = server.order.filter((id) => id !== task.id);
    const index = input.nextId ? next.indexOf(input.nextId) : next.length;
    expect(index).toBeGreaterThanOrEqual(0);
    expect(input.previousId).toBe(next[index - 1] ?? null);
    next.splice(index, 0, task.id);
    server.order = next;
    server.boardRevision = (BigInt(server.boardRevision) + 1n).toString();
    server.task = {
      ...server.task,
      status: input.status ?? server.task.status,
      revision: input.status
        ? (BigInt(server.task.revision) + 1n).toString()
        : server.task.revision,
    };
    const view = projectViews(project.id).find((view) => view.id === viewIds.board);
    return route.fulfill({
      headers: { ETag: `"${server.boardRevision}"` },
      json: { data: { ...view, revision: server.boardRevision } },
    });
  });
  return server;
}

function lane(page: Page, name: string) {
  return page.getByRole("region", { name, exact: true });
}

async function center(locator: Locator) {
  const box = await locator.boundingBox();
  if (!box) throw new Error("Expected a visible board control");
  return { x: box.x + box.width / 2, y: box.y + box.height / 2 };
}

test("persists anchored moves and keeps manual order scoped to one view", async ({ page }) => {
  const server = await setup(page);
  await page.goto(url);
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

  await page.reload();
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
  await page.goto(url);
  const start = await center(
    lane(page, "Todo").getByRole("button", { name: task.title, exact: true })
  );
  const target = await center(lane(page, "In Progress").getByRole("heading"));
  await page.mouse.move(start.x, start.y);
  await page.mouse.down();
  await page.mouse.move(target.x, target.y, { steps: 8 });
  server.task = { ...server.task, title: "Book morning train", revision: "13" };
  server.boardRevision = "9007199254741001";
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
  await page.goto(url);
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
  await page.goto(url);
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

  test("touch drags a card and leaves archived boards read-only", async ({ page, context }) => {
    const server = await setup(page);
    const session = await context.newCDPSession(page);
    await page.goto(url);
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
    await page.reload();
    await expect(page.getByText("Archived", { exact: true })).toBeVisible();
    await expect(progress.getByText(task.title)).toBeVisible();
    await expect(page.getByRole("button", { name: `Move ${task.title}` })).toHaveCount(0);
    await expect(page.getByRole("button", { name: task.title, exact: true })).toHaveCount(0);
  });
});
