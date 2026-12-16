import type { ProjectDto, TaskDto } from "@milestones/contracts";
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
const url = `/#/projects/${project.id}/views/${viewIds.board}`;
const projectPath = `/web/api/v1/projects/${project.id}`;

async function setup(page: Page) {
  const server = {
    task: { ...task },
    archived: false,
    writes: [] as { ifMatch: string | null; status: TaskDto["status"] }[],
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
  await page.route(`${projectPath}/tasks?*`, (route) =>
    route.fulfill({ json: { items: [server.task], total: 1 } })
  );
  await page.route(`${projectPath}/views?*`, (route) => {
    const items = projectViews(project.id);
    return route.fulfill({ json: { items, total: items.length } });
  });
  await page.route(`${projectPath}/tasks/${task.id}`, (route) => {
    const request = route.request();
    expect(request.method()).toBe("PATCH");
    expect(request.headers()["x-milestones-csrf"]).toBe("1");
    const input = request.postDataJSON();
    expect(Object.keys(input)).toEqual(["status"]);
    const ifMatch = request.headers()["if-match"];
    server.writes.push({ ifMatch, status: input.status });
    if (ifMatch !== `"${server.task.revision}"`) return route.fulfill({ status: 412 });
    server.task = {
      ...server.task,
      status: input.status,
      revision: (BigInt(server.task.revision) + 1n).toString(),
    };
    return route.fulfill({
      headers: { ETag: `"${server.task.revision}"` },
      json: { data: server.task },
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

test("moves an authenticated card by mouse and keyboard and persists its status", async ({
  page,
}) => {
  const server = await setup(page);
  await page.goto(url);
  await expect(page.getByRole("link", { name: "Board" })).toHaveAttribute("aria-current", "page");
  const todo = lane(page, "Todo");
  const progress = lane(page, "In Progress");
  const done = lane(page, "Done");
  const start = await center(todo.getByRole("button", { name: task.title, exact: true }));
  const target = await center(progress.getByRole("heading"));
  await page.mouse.move(start.x, start.y);
  await page.mouse.down();
  await page.mouse.move(target.x, target.y, { steps: 8 });
  await page.mouse.up();

  const grip = progress.getByRole("button", { name: `Move ${task.title}` });
  await expect(grip).toBeVisible();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await grip.press("ArrowDown");
  await grip.press("ArrowRight");
  const moved = done.getByRole("button", { name: task.title, exact: true });
  await expect(moved).toBeVisible();
  expect(server.writes).toEqual([
    { ifMatch: '"12"', status: "inProgress" },
    { ifMatch: '"13"', status: "done" },
  ]);

  await page.reload();
  await expect(moved).toBeVisible();
  await page.getByRole("link", { name: "Table" }).click();
  await expect(page.getByText("Done", { exact: true })).toBeVisible();
});

test("requires explicit review when a task changes after drag starts", async ({ page }) => {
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
  await page.mouse.up();

  const review = page.getByRole("dialog", { name: "Task Details" });
  await expect(review.getByRole("alert")).toContainText("The task changed");
  const save = review.getByRole("button", { name: "Save Changes" });
  await expect(save).toHaveCount(0);
  await review.getByRole("button", { name: "Refresh" }).click();
  await expect(review.getByLabel("Task title")).toHaveValue("Book morning train");
  await expect(review.getByLabel("Status")).toHaveValue("inProgress");
  expect(server.writes).toEqual([{ ifMatch: '"12"', status: "inProgress" }]);
  await save.click();
  await expect(
    lane(page, "In Progress").getByRole("button", { name: "Book morning train", exact: true })
  ).toBeVisible();
  expect(server.writes).toEqual([
    { ifMatch: '"12"', status: "inProgress" },
    { ifMatch: '"13"', status: "inProgress" },
  ]);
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
    expect(server.writes).toEqual([{ ifMatch: '"12"', status: "inProgress" }]);

    server.archived = true;
    await page.reload();
    await expect(page.getByText("Archived", { exact: true })).toBeVisible();
    await expect(progress.getByText(task.title)).toBeVisible();
    await expect(page.getByRole("button", { name: `Move ${task.title}` })).toHaveCount(0);
    await expect(page.getByRole("button", { name: task.title, exact: true })).toHaveCount(0);
  });
});
