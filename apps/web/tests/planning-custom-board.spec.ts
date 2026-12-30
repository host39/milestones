import type {
  BoardTaskDto,
  IterationDto,
  MoveBoardTaskRequest,
  PatchViewRequest,
  WipStatusDto,
} from "@milestones/contracts";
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
import { projectViews, viewIds } from "./fixtures/views";

const field = "01994860-38b2-7123-8316-78234be12251";
const iteration = "01994860-38b2-7123-8316-78234be12252";
const review = "01994860-38b2-7123-8316-78234be12253";
const ready = "01994860-38b2-7123-8316-78234be12254";
const holding = "01994860-38b2-7123-8316-78234be12255";
const past = "01994860-38b2-7123-8316-78234be12259";
const upcoming = "01994860-38b2-7123-8316-78234be12258";
const fieldRevision = "9007199254741993";
const url = `${projectUrl}/${viewIds.board}`;
const fieldsPath = viewsPath.replace(/\/views$/, "/fields");
const boardPath = `${viewsPath}/${viewIds.board}`;
const option = (id: string, name: string) => ({ id, name, color: [0, 0, 0], description: "" });
const nextRevision = (revision: string) => String(BigInt(revision) + 1n);

function lane(page: Page, name: string) {
  return page.getByRole("region", { name, exact: true });
}

test("removes a reviewed unavailable option limit and keeps the remaining limits", async ({
  page,
}) => {
  const { server, state } = await setupColumns(page);
  const path = `${boardPath}/wip-limits`;
  const entries = [
    { lane: { kind: "singleSelect", id: holding }, maxItems: 3, count: 0, warning: false },
    { lane: { kind: "singleSelect", id: past }, maxItems: 1, count: 0, warning: false },
    { lane: { kind: "singleSelect", id: review }, maxItems: 2, count: 2, warning: false },
  ] satisfies WipStatusDto[];
  let limits = entries;
  const writes: [string, string][] = [];
  await page.route(path, (route) =>
    route.fulfill({
      headers: { ETag: `"${server.revision}"` },
      json: { items: limits, total: limits.length },
    })
  );
  await page.route(`${path}/options/${holding}`, (route) => {
    const request = route.request();
    const headers = request.headers();
    expect(request.method()).toBe("DELETE");
    expect(request.postData()).toBeNull();
    writes.push([headers["if-match"], headers["x-field-revision"]]);
    if (writes.length === 1) state.fieldRevision = nextRevision(state.fieldRevision);
    if (headers["x-field-revision"] !== state.fieldRevision) return route.fulfill({ status: 412 });
    limits = entries.slice(1);
    server.revision = nextRevision(server.revision);
    return route.fulfill({ status: 204 });
  });

  await page.goto(url);
  const unavailable = page.getByRole("region", { name: "Unavailable Column Limits" });
  const removed = unavailable.getByRole("listitem").filter({ hasText: holding });
  await expect(lane(page, "Review").getByRole("heading")).toHaveText("Review 2 / 2");
  await removed.getByRole("button", { name: "Remove Limit" }).click();
  await expect(unavailable.getByRole("alert")).toContainText("The Board changed.");
  await expect(removed).toBeVisible();
  await page.getByRole("button", { name: "Refresh", exact: true }).click();
  await removed.getByRole("button", { name: "Remove Limit" }).click();
  await expect(removed).toHaveCount(0);
  await expect(unavailable.getByRole("listitem").filter({ hasText: past })).toBeVisible();
  await expect(lane(page, "Review").getByRole("heading")).toHaveText("Review 2 / 2");
  expect(writes).toEqual([
    [`"${initialRevision}"`, fieldRevision],
    [`"${initialRevision}"`, nextRevision(fieldRevision)],
  ]);
});

function moveRows(rows: BoardTaskDto[], input: MoveBoardTaskRequest) {
  const moved = rows.find((item) => item.task.id === task.id);
  if (!moved) throw new Error("Expected the moving task");
  const columnId = input.value?.value ?? null;
  const rest = rows.filter((item) => item.task.id !== task.id);
  const peers = rest.filter((item) => item.columnId === columnId);
  const anchor = input.nextId;
  const position = anchor ? peers.findIndex((item) => item.task.id === anchor) : peers.length;
  expect(position).toBeGreaterThanOrEqual(0);
  expect(input.previousId).toBe(peers[position - 1]?.task.id ?? null);
  const index = anchor ? rest.findIndex((item) => item.task.id === anchor) : rest.length;
  const revision =
    moved.columnId === columnId ? moved.task.revision : nextRevision(moved.task.revision);
  const updated = { ...moved.task, revision };
  rest.splice(index, 0, { task: updated, columnId });
  return { updated, rows: rest };
}

async function setupColumns(page: Page, selected: string | null = field) {
  const server = await setup(page);
  const state = {
    selected,
    rows: [
      { task, columnId: null },
      { task: companion, columnId: review },
      { task: finished, columnId: review },
    ] as BoardTaskDto[],
    options: [option(review, "Review"), option(ready, "Ready")],
    fieldRevision,
    calendar: [
      {
        id: past,
        ordinal: 1,
        firstDate: "2020-01-01",
        lastDate: "2020-01-07",
        durationDays: 7,
        name: "Pilot",
      },
      {
        id: upcoming,
        ordinal: 2,
        firstDate: "2099-01-01",
        lastDate: "2099-01-07",
        durationDays: 7,
        name: null,
      },
    ] as IterationDto[],
    mixedCalendar: false,
    calendarRequests: [] as number[],
    mixed: undefined as "field" | "view" | undefined,
    patches: [] as { ifMatch: string; input: PatchViewRequest }[],
    moves: [] as { ifMatch: string; input: MoveBoardTaskRequest }[],
    requests: [] as { offset: number; filter: string | null }[],
  };
  function views() {
    return projectViews(task.projectId).map((view) =>
      view.id === viewIds.board
        ? {
            ...view,
            boardColumnFieldId: state.selected,
            boardSwimlane: server.boardSwimlane,
            revision: server.revision,
            sort: server.sort,
          }
        : view
    );
  }
  function viewReply() {
    return {
      headers: { ETag: `"${server.revision}"` },
      json: { data: views().find((view) => view.id === viewIds.board) },
    };
  }
  await page.route(`${viewsPath}?*`, (route) =>
    route.fulfill({ json: { items: views(), total: 3 } })
  );
  await page.route(`${fieldsPath}?*`, (route) =>
    route.fulfill({
      json: {
        items: [
          { id: field, title: "Stage", type: "singleSelect", projectId: task.projectId },
          { id: iteration, title: "Cycle", type: "iteration", projectId: task.projectId },
        ].map((item, order) => ({
          ...item,
          order,
          unit: null,
          revision: state.fieldRevision,
          createdAt: task.createdAt,
          updatedAt: task.updatedAt,
        })),
        total: 2,
      },
    })
  );
  await page.route(boardPath, (route) => {
    const request = route.request();
    expect(request.method()).toBe("PATCH");
    expect(request.headers()["x-milestones-csrf"]).toBeUndefined();
    const input: PatchViewRequest = request.postDataJSON();
    state.patches.push({ ifMatch: request.headers()["if-match"], input });
    if (input.boardColumnFieldId !== undefined) state.selected = input.boardColumnFieldId;
    server.revision = nextRevision(server.revision);
    return route.fulfill(viewReply());
  });
  await page.route(`${boardPath}/board-tasks?*`, (route) => {
    if (state.selected !== field && state.selected !== iteration)
      return route.fulfill({
        status: 422,
        json: { error: "Unsupported", code: "CUSTOM_BOARD_REQUIRED" },
      });
    const query = new URL(route.request().url()).searchParams;
    const offset = Number(query.get("offset"));
    const filter = query.get("filter");
    expect(query.get("limit")).toBe("100");
    state.requests.push({ offset, filter });
    const visible =
      filter === "status:todo"
        ? state.rows.filter(({ task }) => task.status === "todo")
        : state.rows;
    return route.fulfill({
      headers: { "X-View-Revision": offset && state.mixed === "view" ? "2" : server.revision },
      json: {
        data: {
          fieldId: state.selected,
          fieldRevision: offset && state.mixed === "field" ? "2" : state.fieldRevision,
          source:
            state.selected === field
              ? { type: "singleSelect", options: state.options }
              : { type: "iteration" },
          items: visible.slice(offset, offset + 1),
          total: visible.length,
        },
      },
    });
  });
  await page.route(`${fieldsPath}/${iteration}/iterations?*`, (route) => {
    const query = new URL(route.request().url()).searchParams;
    const offset = Number(query.get("offset"));
    expect(query.get("limit")).toBe("100");
    state.calendarRequests.push(offset);
    return route.fulfill({
      headers: { ETag: `"${offset && state.mixedCalendar ? "2" : state.fieldRevision}"` },
      json: { items: state.calendar.slice(offset, offset + 1), total: state.calendar.length },
    });
  });
  await page.route(`${boardPath}/tasks/${task.id}/move-column`, (route) => {
    const request = route.request();
    expect(request.method()).toBe("POST");
    expect(request.headers()["x-milestones-csrf"]).toBeUndefined();
    const input: MoveBoardTaskRequest = request.postDataJSON();
    const ifMatch = request.headers()["if-match"];
    state.moves.push({ ifMatch, input });
    if (
      ifMatch !== `"${server.revision}"` ||
      input.taskRevision !== server.task.revision ||
      input.fieldRevision !== state.fieldRevision ||
      input.fieldId !== state.selected
    )
      return route.fulfill({ status: 412 });
    const { updated, rows } = moveRows(state.rows, input);
    state.rows = rows;
    server.task = updated;
    server.revision = nextRevision(server.revision);
    return route.fulfill(viewReply());
  });
  return { server, state };
}

test("selects single-select columns and moves cards with lane neighbors and revisions", async ({
  page,
}) => {
  const { server, state } = await setupColumns(page, null);
  await page.goto(url);
  await expect(
    lane(page, "Todo").getByRole("button", { name: task.title, exact: true })
  ).toBeVisible();
  await page.getByRole("button", { name: "New View" }).click();
  const newView = page.getByRole("dialog", { name: "New View" });
  await newView.getByLabel("Layout").selectOption("board");
  await expect(newView.getByLabel("Column Source")).toHaveCount(0);
  await newView.getByRole("button", { name: "Discard" }).click();
  await openDisplay(page);
  await page.getByRole("button", { name: "Edit View" }).click();
  const source = page.getByLabel("Column Source");
  await expect(source.getByRole("option", { name: "Stage" })).toHaveCount(1);
  await expect(source.getByRole("option", { name: "Cycle" })).toHaveCount(1);
  await source.selectOption(field);
  await page.getByRole("button", { name: "Save Changes" }).click();

  const grip = (name: string) =>
    lane(page, name).getByRole("button", { name: `Move ${task.title}` });
  await expect(grip("No Value")).toBeEnabled();
  await expect(page.locator("[data-board-column] h2")).toHaveText([
    "Review 2",
    "Ready 0",
    "No Value 1",
  ]);
  expect(state.requests).toEqual([0, 1, 2].map((offset) => ({ offset, filter: null })));

  await grip("No Value").press("ArrowLeft");
  await expect(grip("Ready")).toBeFocused();
  await expect(lane(page, "No Value").locator("[data-board-card]")).toHaveCount(0);
  const start = await center(grip("Ready"));
  const target = await center(lane(page, "Review").getByRole("heading"));
  await page.mouse.move(start.x, start.y);
  await page.mouse.down();
  await page.mouse.move(target.x, target.y, { steps: 8 });
  await page.mouse.up();
  const cards = lane(page, "Review").locator("[data-board-card]");
  await expect(cards.first()).toHaveAttribute("data-board-card", task.id);
  await expect(lane(page, "Ready").locator("[data-board-card]")).toHaveCount(0);
  await grip("Review").press("ArrowDown");
  await expect(cards.nth(1)).toHaveAttribute("data-board-card", task.id);
  await grip("Review").click();
  await page.getByLabel(`Move ${task.title} to column`).selectOption("no-value");
  await expect(grip("No Value")).toBeEnabled();
  expect(state.moves).toEqual([
    {
      ifMatch: '"9007199254740994"',
      input: {
        fieldId: field,
        fieldRevision,
        taskRevision: "12",
        previousId: null,
        nextId: null,
        value: { type: "singleSelect", value: ready },
      },
    },
    {
      ifMatch: '"9007199254740995"',
      input: {
        fieldId: field,
        fieldRevision,
        taskRevision: "13",
        previousId: null,
        nextId: companion.id,
        value: { type: "singleSelect", value: review },
      },
    },
    {
      ifMatch: '"9007199254740996"',
      input: {
        fieldId: field,
        fieldRevision,
        taskRevision: "14",
        previousId: companion.id,
        nextId: finished.id,
        value: { type: "singleSelect", value: review },
      },
    },
    {
      ifMatch: '"9007199254740997"',
      input: {
        fieldId: field,
        fieldRevision,
        taskRevision: "14",
        previousId: null,
        nextId: null,
        value: null,
      },
    },
  ]);

  await openDisplay(page);
  await page.getByRole("button", { name: "Edit View" }).click();
  await source.selectOption("");
  await page.getByRole("button", { name: "Save Changes" }).click();
  await expect(
    lane(page, "Todo").getByRole("button", { name: task.title, exact: true })
  ).toBeVisible();
  expect(state.patches).toEqual([
    { ifMatch: `"${initialRevision}"`, input: { boardColumnFieldId: field } },
    { ifMatch: '"9007199254740998"', input: { boardColumnFieldId: null } },
  ]);
  expect(server.writes).toEqual([]);
  expect(server.statusWrites).toEqual([]);
});

test("scrolls a four-lane desktop Board in one row and moves cards from the last lane", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1024, height: 1200 });
  const { state } = await setupColumns(page);
  state.options.push(option(holding, "Holding"));
  const lastPage = page.waitForResponse((response) => {
    const request = new URL(response.url());
    return (
      response.ok() &&
      request.pathname === `${boardPath}/board-tasks` &&
      request.searchParams.get("offset") === String(state.rows.length - 1)
    );
  });
  await Promise.all([lastPage, openPlanning(page, () => page.goto(url))]);
  const board = page.locator(".board");
  const columns = board.locator("[data-board-column]");
  await expect(columns).toHaveCount(4);
  await expect(board).toHaveAttribute("data-scroll-columns", "true");
  expect(
    await board.evaluate((element) => ({
      rows: new Set(Array.from(element.children, (column) => column.getBoundingClientRect().top))
        .size,
      scrolls: element.scrollWidth > element.clientWidth,
    }))
  ).toEqual({ rows: 1, scrolls: true });

  const grip = lane(page, "No Value").getByRole("button", { name: `Move ${task.title}` });
  await expect(grip).not.toBeInViewport();
  await page.getByRole("button", { name: "Next column" }).click();
  await expect(grip).toBeInViewport({ ratio: 1 });
  await expect.poll(() => board.evaluate((element) => element.scrollLeft)).toBeGreaterThan(0);
  const destination = lane(page, "Holding").getByRole("heading");
  await expect(destination).toBeInViewport({ ratio: 1 });
  const start = await center(grip);
  const target = await center(destination);
  await page.mouse.move(start.x, start.y);
  await page.mouse.down();
  await page.mouse.move(target.x, target.y, { steps: 8 });
  await page.mouse.up();
  await expect(
    lane(page, "Holding").getByRole("button", { name: task.title, exact: true })
  ).toBeVisible();
  await expect(lane(page, "No Value").locator("[data-board-card]")).toHaveCount(0);
  expect(state.moves).toEqual([
    {
      ifMatch: `"${initialRevision}"`,
      input: {
        fieldId: field,
        fieldRevision,
        taskRevision: "12",
        previousId: null,
        nextId: null,
        value: { type: "singleSelect", value: holding },
      },
    },
  ]);
});

test("rejects mixed Board revisions and a gesture from an older option snapshot", async ({
  page,
}) => {
  test.setTimeout(60_000);
  const { state } = await setupColumns(page);
  for (const mixed of ["field", "view"] as const) {
    state.mixed = mixed;
    const previousRequests = state.requests.length;
    if (mixed === "field") await openPlanning(page, () => page.goto(url));
    else await openPlanning(page, () => page.reload());
    await expect
      .poll(() => state.requests.slice(previousRequests))
      .toEqual([
        { offset: 0, filter: null },
        { offset: 1, filter: null },
      ]);
    await expect(page.getByRole("alert")).toContainText("Couldn’t load your workspace");
    await expect(page.getByText(task.title)).toHaveCount(0);
  }
  state.mixed = undefined;
  await page.getByRole("button", { name: "Try Again" }).click();
  const grip = lane(page, "No Value").getByRole("button", { name: `Move ${task.title}` });
  const start = await center(grip);
  const target = await center(lane(page, "Review").getByRole("heading"));
  await page.mouse.move(start.x, start.y);
  await page.mouse.down();
  await page.mouse.move(target.x, target.y, { steps: 8 });
  await expect(lane(page, "Review")).toHaveAttribute("data-drop", "true");
  state.options = [option(review, "Check"), option(ready, "Ready")];
  state.fieldRevision = nextRevision(state.fieldRevision);
  const refresh = page.getByRole("button", { name: "Refresh", exact: true });
  await refresh.evaluate((element: HTMLButtonElement) => element.click());
  await expect(lane(page, "Check")).toBeVisible();
  await expect(refresh).toBeEnabled();
  await page.mouse.up();
  await expect(page.getByRole("alert")).toContainText("The board changed");
  await expect(grip).toHaveAttribute("aria-disabled", "true");
  expect(state.moves).toEqual([]);
});

test("keeps filtered, sorted, archived and unsupported custom Boards read-only", async ({
  page,
}) => {
  test.setTimeout(60_000);
  const { server, state } = await setupColumns(page);
  await openPlanning(page, () => page.goto(`${url}?filter=status%3Atodo`));
  await expect(lane(page, "Review").getByRole("heading")).toHaveText("Review 0");
  await expect(
    lane(page, "No Value").getByRole("button", { name: task.title, exact: true })
  ).toBeVisible();
  await expect(page.getByRole("button", { name: /^Move / })).toHaveCount(0);
  expect(state.requests).toEqual([{ offset: 0, filter: "status:todo" }]);

  server.sort = [{ field: "title", direction: "asc" }];
  await page.goto(url);
  await expect(
    lane(page, "Review").getByRole("button", { name: companion.title, exact: true })
  ).toBeVisible();
  await expect(page.getByRole("button", { name: /^Move / })).toHaveCount(0);

  server.sort = [];
  server.archived = true;
  await openPlanning(page, () => page.reload());
  await expect(lane(page, "No Value").getByText(task.title)).toBeVisible();
  await expect(page.getByRole("button", { name: task.title, exact: true })).toHaveCount(0);
  await expect(page.getByRole("button", { name: /^Move / })).toHaveCount(0);

  state.selected = holding;
  await openPlanning(page, () => page.reload());
  await expect(page.getByText("This Board’s column field is unavailable here.")).toBeVisible();
  await expect(page.locator("[data-board-column]")).toHaveCount(0);
  expect(state.moves).toEqual([]);
});

test("selects and moves between retained iteration lanes and No Value", async ({ page }) => {
  const { state } = await setupColumns(page, null);
  state.rows = [
    { task, columnId: null },
    { task: companion, columnId: past },
    { task: finished, columnId: past },
  ];
  await openPlanning(page, () => page.goto(url));
  await expect(
    lane(page, "Todo").getByRole("button", { name: task.title, exact: true })
  ).toBeVisible();
  await openDisplay(page);
  await page.getByRole("button", { name: "Edit View" }).click();
  await page.getByLabel("Column Source").selectOption({ label: "Cycle" });
  await page.getByRole("button", { name: "Save Changes" }).click();
  await expect(page.locator("[data-board-column] h2")).toHaveText([
    "Pilot 2",
    "Iteration 2 0",
    "No Value 1",
  ]);
  expect(state.calendarRequests).toEqual([0, 1]);
  expect(state.patches).toEqual([
    { ifMatch: `"${initialRevision}"`, input: { boardColumnFieldId: iteration } },
  ]);

  const grip = (name: string) =>
    lane(page, name).getByRole("button", { name: `Move ${task.title}` });
  await grip("No Value").click();
  const destination = page.getByLabel(`Move ${task.title} to column`);
  await destination.selectOption(past);
  await expect(grip("Pilot")).toBeFocused();
  await expect(lane(page, "Pilot").locator("[data-board-card]").last()).toHaveAttribute(
    "data-board-card",
    task.id
  );
  await grip("Pilot").click();
  await destination.selectOption("no-value");
  await expect(grip("No Value")).toBeFocused();
  expect(state.moves).toEqual([
    {
      ifMatch: `"${nextRevision(initialRevision)}"`,
      input: {
        fieldId: iteration,
        fieldRevision,
        taskRevision: "12",
        previousId: finished.id,
        nextId: null,
        value: { type: "iteration", value: past },
      },
    },
    {
      ifMatch: '"9007199254740995"',
      input: {
        fieldId: iteration,
        fieldRevision,
        taskRevision: "13",
        previousId: null,
        nextId: null,
        value: null,
      },
    },
  ]);
});

test("rejects a later calendar page with a stale field revision and unknown lane assignments", async ({
  page,
}) => {
  const { state } = await setupColumns(page, iteration);
  state.rows = [{ task, columnId: past }];
  state.mixedCalendar = true;
  await openPlanning(page, () => page.goto(url));
  await expect.poll(() => state.calendarRequests).toEqual([0, 1]);
  await expect(page.getByRole("alert")).toContainText("Couldn’t load your workspace");
  await expect(page.locator("[data-board-column]")).toHaveCount(0);
  state.mixedCalendar = false;
  state.rows = [{ task, columnId: holding }];
  await page.getByRole("button", { name: "Try Again" }).click();
  await expect.poll(() => state.calendarRequests).toEqual([0, 1, 0, 1]);
  await expect(page.getByRole("alert")).toContainText("Couldn’t load your workspace");
  await expect(page.locator("[data-board-column]")).toHaveCount(0);

  state.rows = [{ task, columnId: null }];
  state.calendar = [];
  await page.getByRole("button", { name: "Try Again" }).click();
  await expect(page.locator("[data-board-column] h2")).toHaveText(["No Value 1"]);
  expect(state.moves).toEqual([]);
});

test("shows typed single-select, iteration, and No Value limits in saved Boards", async ({
  page,
}) => {
  test.setTimeout(60_000);
  const { server, state } = await setupColumns(page);
  let unassignedMaximum = 0;
  const limitsRead = () =>
    page.waitForResponse(
      (response) =>
        response.ok() &&
        response.request().method() === "GET" &&
        new URL(response.url()).pathname === `${boardPath}/wip-limits`
    );
  await page.route(`${boardPath}/wip-limits`, (route) => {
    const request = route.request();
    const isIteration = state.selected === iteration;
    const lane = isIteration
      ? { kind: "iteration", id: past }
      : { kind: "singleSelect", id: review };
    const unassigned = { kind: "unassigned" };
    const limits = [
      { lane, maxItems: 1, count: 2, warning: true },
      { lane: unassigned, maxItems: unassignedMaximum, count: 1, warning: 1 > unassignedMaximum },
    ];
    if (request.method() === "GET")
      return route.fulfill({
        json: { items: limits, total: 2 },
        headers: { ETag: `"${server.revision}"` },
      });
    expect(request.method()).toBe("PUT");
    expect(request.headers()["if-match"]).toBe(`"${server.revision}"`);
    expect(request.postDataJSON()).toEqual({
      limits: [
        { lane, maxItems: 1 },
        { lane: unassigned, maxItems: 5 },
      ],
    });
    unassignedMaximum = 5;
    server.revision = nextRevision(server.revision);
    return route.fulfill({ status: 204, headers: { ETag: `"${server.revision}"` } });
  });
  await Promise.all([limitsRead(), openPlanning(page, () => page.goto(url))]);
  await expect(lane(page, "Review").getByRole("heading")).toHaveText("Review 2 / 1");
  await expect(lane(page, "No Value").getByRole("heading")).toHaveText("No Value 1 / 0");

  state.selected = iteration;
  state.rows = [
    { task, columnId: null },
    { task: companion, columnId: past },
    { task: finished, columnId: past },
  ];
  await Promise.all([limitsRead(), openPlanning(page, () => page.reload())]);
  await expect(lane(page, "Pilot").getByRole("heading")).toHaveText("Pilot 2 / 1");
  await lane(page, "No Value").getByRole("button", { name: "Edit Limit for No Value" }).click();
  const dialog = page.getByRole("dialog", { name: "Limit for No Value" });
  await dialog.getByLabel("Work-in-Progress Limit").fill("5");
  const written = page.waitForRequest(
    (request) => request.method() === "PUT" && request.url().endsWith("/wip-limits")
  );
  await dialog.getByRole("button", { name: "Save Limit" }).click();
  await written;
  await expect(dialog).toHaveCount(0);
  await expect(lane(page, "No Value").getByRole("heading")).toHaveText("No Value 1 / 5");
});

test("groups sorted custom columns and applies filters to saved Priority swimlanes", async ({
  page,
}) => {
  const { server, state } = await setupColumns(page);
  server.boardSwimlane = "priority";
  server.sort = [{ field: "title", direction: "asc" }];
  state.rows = [
    { task: { ...task, priority: "urgent" }, columnId: null },
    { task: { ...finished, priority: "high" }, columnId: review },
    { task: { ...companion, priority: "high" }, columnId: review },
  ];
  await openPlanning(page, () => page.goto(url));
  const board = page.getByRole("table", { name: "Board by Priority" });
  const row = (name: string) =>
    board.getByRole("row").filter({ has: page.getByRole("rowheader", { name }) });
  const urgent = row("Urgent");
  const high = row("High");
  const reviewHeader = board.getByRole("columnheader", { name: "Review", exact: true });
  const unassignedHeader = board.getByRole("columnheader", { name: "No Value", exact: true });
  await expect(reviewHeader).toHaveText("Review 2");
  await expect(high.getByRole("cell").first().locator(".task-card")).toHaveText([
    finished.title,
    companion.title,
  ]);
  await expect(
    urgent.getByRole("cell").last().getByRole("button", { name: task.title, exact: true })
  ).toBeVisible();

  await page.goto(`${url}?filter=status%3Atodo`);
  await expect(reviewHeader).toHaveText("Review 0");
  await expect(unassignedHeader).toHaveText("No Value 1");
  await expect(high.getByRole("button")).toHaveCount(0);
  await expect(urgent.getByRole("button", { name: task.title, exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: /^Move / })).toHaveCount(0);

  server.sort = [];
  state.selected = iteration;
  state.rows = [
    { task: { ...task, priority: "urgent" }, columnId: null },
    { task: { ...companion, priority: "high" }, columnId: past },
  ];
  await page.goto(url);
  await expect(board.getByRole("columnheader", { name: "Pilot", exact: true })).toHaveText(
    "Pilot 1"
  );
  await expect(board.getByRole("columnheader", { name: "Iteration 2", exact: true })).toHaveText(
    "Iteration 2 0"
  );
  await expect(
    high.getByRole("cell").first().getByRole("button", { name: companion.title, exact: true })
  ).toBeVisible();
  await expect(
    urgent.getByRole("cell").last().getByRole("button", { name: task.title, exact: true })
  ).toBeVisible();
  await expect(page.getByRole("button", { name: /^Move / })).toHaveCount(0);
  expect(state.moves).toEqual([]);
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(board).toBeVisible();
  const scroll = board.locator("..");
  await page.getByRole("button", { name: "Next column" }).click();
  await expect.poll(() => scroll.evaluate((element) => element.scrollLeft)).toBeGreaterThan(0);
});
