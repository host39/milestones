import type { ReplaceWipLimitsRequest, WipStatusDto } from "@milestones/contracts";
import { expect, type Page } from "@playwright/test";
import { initialRevision, projectUrl, setup, task, viewsPath } from "./fixtures/order";
import { test } from "./fixtures/test";
import { viewIds } from "./fixtures/views";

const path = `${viewsPath}/${viewIds.board}/wip-limits`;
const url = `${projectUrl}/${viewIds.board}`;
const todo = { kind: "status", status: "todo" } as const;
const progress = { kind: "status", status: "inProgress" } as const;
const nextRevision = (revision: string) => String(BigInt(revision) + 1n);

async function setupLimits(page: Page) {
  const server = await setup(page);
  const state = {
    filters: [] as (string | null)[],
    writes: [] as { input: ReplaceWipLimitsRequest; ifMatch: string }[],
    limits: [
      { lane: todo, maxItems: 0 },
      { lane: progress, maxItems: 2 },
    ] as ReplaceWipLimitsRequest["limits"],
    stale: false,
    mixed: false,
  };
  await page.route(/\/wip-limits(?:\?|$)/, (route) => {
    const request = route.request();
    expect(new URL(request.url()).pathname).toBe(path);
    if (request.method() === "GET") {
      const filter = new URL(request.url()).searchParams.get("filter");
      state.filters.push(filter);
      const items = state.limits.map(({ lane, maxItems }): WipStatusDto => {
        expect(lane.kind).toBe("status");
        const status = lane.kind === "status" ? lane.status : "";
        const count =
          filter === "status:done"
            ? 0
            : Number(server.task.status === status) + Number(status === "inProgress");
        return { lane, maxItems, count, warning: count > maxItems };
      });
      return route.fulfill({
        json: { items, total: items.length },
        headers: { ETag: `"${state.mixed ? "2" : server.revision}"` },
      });
    }
    expect(request.method()).toBe("PUT");
    expect(request.headers()["x-milestones-csrf"]).toBeUndefined();
    const input: ReplaceWipLimitsRequest = request.postDataJSON();
    const ifMatch = request.headers()["if-match"];
    state.writes.push({ input, ifMatch });
    if (state.stale) {
      state.stale = false;
      state.limits = [
        { lane: todo, maxItems: 3 },
        { lane: progress, maxItems: 9 },
      ];
      server.revision = nextRevision(server.revision);
    }
    if (ifMatch !== `"${server.revision}"`) return route.fulfill({ status: 412 });
    state.limits = input.limits;
    server.revision = nextRevision(server.revision);
    return route.fulfill({ status: 204, headers: { ETag: `"${server.revision}"` } });
  });
  return { server, state };
}

const lane = (page: Page, name: string) => page.getByRole("region", { name, exact: true });
const limitEditor = (page: Page, name: string) =>
  page.getByRole("dialog", { name: `Limit for ${name}` });

async function editLimit(page: Page, name: string) {
  await lane(page, name)
    .getByRole("button", { name: `Edit Limit for ${name}` })
    .click();
  return limitEditor(page, name);
}

test("shows authoritative filtered limits and refreshes counts after advisory moves", async ({
  page,
}) => {
  const { state } = await setupLimits(page);
  state.limits[1].maxItems = 1;
  await page.goto(`${url}?filter=status%3Adone`);
  const todoLane = lane(page, "Todo");
  const activeLane = lane(page, "In Progress");
  await expect(todoLane.getByRole("heading")).toHaveText("Todo 0 / 0");
  await expect(activeLane.getByRole("heading")).toHaveText("In Progress 0 / 1");
  await expect(page.getByText(/^Over the work-in-progress limit/)).toHaveCount(0);
  expect(state.filters).toEqual(["status:done"]);

  await page.goto(`${url}?filter=`);
  await expect(todoLane.getByRole("heading")).toHaveText("Todo 1 / 0");
  await expect(todoLane.getByText("Over the work-in-progress limit of 0.")).toBeVisible();
  const move = todoLane.getByRole("button", { name: `Move ${task.title}` });
  await move.press("ArrowRight");
  await expect(todoLane.getByRole("heading")).toHaveText("Todo 0 / 0");
  await expect(activeLane.getByRole("heading")).toHaveText("In Progress 2 / 1");
  await expect(activeLane.getByText("Over the work-in-progress limit of 1.")).toBeVisible();
  expect(state.filters).toEqual(["status:done", "", ""]);
  expect(state.writes).toEqual([]);
});

test("clears a single limit with blank and preserves zero and other limits", async ({ page }) => {
  const { state } = await setupLimits(page);
  await page.goto(url);
  const first = await editLimit(page, "Todo");
  const maximum = first.getByLabel("Work-in-Progress Limit");
  await expect(maximum).toHaveValue("0");
  await maximum.fill("");
  await first.getByRole("button", { name: "Save Limit" }).click();
  await expect(first).toHaveCount(0);
  await expect(lane(page, "Todo").getByRole("heading")).toHaveText("Todo 1");
  await expect(lane(page, "In Progress").getByRole("heading")).toHaveText("In Progress 1 / 2");

  const second = await editLimit(page, "Todo");
  await expect(maximum).toHaveValue("");
  await maximum.fill("0");
  await second.getByRole("button", { name: "Save Limit" }).click();
  await expect(second).toHaveCount(0);
  await expect(lane(page, "Todo").getByRole("heading")).toHaveText("Todo 1 / 0");
  expect(state.writes).toEqual([
    { ifMatch: `"${initialRevision}"`, input: { limits: [{ lane: progress, maxItems: 2 }] } },
    {
      ifMatch: `"${nextRevision(initialRevision)}"`,
      input: {
        limits: [
          { lane: progress, maxItems: 2 },
          { lane: todo, maxItems: 0 },
        ],
      },
    },
  ]);
  expect(state.filters).toEqual([null, null, null]);
});

test("requires reload and review after a stale limit write", async ({ page }) => {
  const { server, state } = await setupLimits(page);
  state.stale = true;
  await page.goto(url);
  const dialog = await editLimit(page, "Todo");
  const maximum = dialog.getByLabel("Work-in-Progress Limit");
  await maximum.fill("1");
  await dialog.getByRole("button", { name: "Save Limit" }).click();
  await expect(dialog.getByRole("alert")).toContainText("The Board changed");
  await expect(maximum).toBeDisabled();
  await dialog.getByRole("button", { name: "Reload Board" }).click();
  await expect(maximum).toHaveValue("3");
  await expect(dialog.getByRole("status")).toContainText("Review the current limit");
  expect(state.writes).toHaveLength(1);
  await maximum.fill("4");
  await dialog.getByRole("button", { name: "Save Limit" }).click();
  await expect(dialog).toHaveCount(0);
  expect(state.writes[1]).toEqual({
    ifMatch: `"${nextRevision(initialRevision)}"`,
    input: {
      limits: [
        { lane: progress, maxItems: 9 },
        { lane: todo, maxItems: 4 },
      ],
    },
  });
  server.archived = true;
  await page.reload();
  await expect(lane(page, "Todo").getByRole("heading")).toHaveText("Todo 1 / 4");
  await expect(page.getByRole("button", { name: /^Edit Limit/ })).toHaveCount(0);
});

test("keeps the Board usable when limit data has a mismatched revision", async ({ page }) => {
  const { state } = await setupLimits(page);
  state.mixed = true;
  await page.goto(url);
  await expect(page.getByText("Couldn’t load column limits.")).toBeVisible();
  await expect(
    lane(page, "Todo").getByRole("button", { name: `Move ${task.title}` })
  ).toBeEnabled();
  await expect(page.getByRole("button", { name: /^Edit Limit/ })).toHaveCount(0);
  state.mixed = false;
  await page.getByRole("button", { name: "Refresh", exact: true }).click();
  await expect(lane(page, "Todo").getByRole("heading")).toHaveText("Todo 1 / 0");
});

test("keeps cards usable when a pending limits read reaches the Board deadline", async ({
  page,
}) => {
  await setupLimits(page);
  await page.addInitScript(() => {
    const timeout = AbortSignal.timeout.bind(AbortSignal);
    AbortSignal.timeout = (milliseconds) => {
      if (milliseconds !== 60000) return timeout(milliseconds);
      const deadline = new AbortController();
      window.addEventListener(
        "board-deadline",
        () => deadline.abort(new DOMException("Board deadline", "TimeoutError")),
        { once: true }
      );
      return deadline.signal;
    };
  });
  const delayed = Promise.withResolvers<void>();
  await page.route(
    path,
    async (route) => {
      await delayed.promise;
      await route.abort();
    },
    { times: 1 }
  );
  const limitsRequest = page.waitForRequest((request) => new URL(request.url()).pathname === path);
  try {
    await page.goto(url);
    await limitsRequest;
    await page.evaluate(() => window.dispatchEvent(new Event("board-deadline")));
    await expect(page.getByText("Couldn’t load column limits.")).toBeVisible();
    await expect(
      lane(page, "Todo").getByRole("button", { name: `Move ${task.title}` })
    ).toBeEnabled();
    await expect(page.getByText("Couldn’t load your workspace")).toHaveCount(0);
  } finally {
    delayed.resolve();
  }
  await page.getByRole("button", { name: "Refresh", exact: true }).click();
  await expect(lane(page, "Todo").getByRole("heading")).toHaveText("Todo 1 / 0");
});

test("keeps an unsaved limit editable through a live count refresh", async ({ page }) => {
  const { server, state } = await setupLimits(page);
  const live = Promise.withResolvers<void>();
  await page.route(
    "**/web/api/v1/changes/stream",
    async (route) => {
      await live.promise;
      await route.fulfill({
        contentType: "text/event-stream",
        body: "retry: 60000\nevent: cursor\ndata: 42\n\n",
      });
    },
    { times: 1 }
  );
  await page.goto(url);
  const dialog = await editLimit(page, "Todo");
  const maximum = dialog.getByLabel("Work-in-Progress Limit");
  await maximum.fill("4");
  server.task = { ...server.task, status: "done" };
  live.resolve();
  await expect(page.locator('[data-board-column="Todo"] h2')).toHaveText("Todo 0 / 0");
  await expect(maximum).toHaveValue("4");
  await expect(maximum).toBeEnabled();
  await expect(dialog.getByRole("alert")).toHaveCount(0);
  await dialog.getByRole("button", { name: "Save Limit" }).click();
  await expect(dialog).toHaveCount(0);
  expect(state.writes).toEqual([
    {
      ifMatch: `"${initialRevision}"`,
      input: {
        limits: [
          { lane: progress, maxItems: 2 },
          { lane: todo, maxItems: 4 },
        ],
      },
    },
  ]);
});
