import AxeBuilder from "@axe-core/playwright";
import type { FieldDto, PatchViewRequest, ViewDto, ViewValuesDto } from "@milestones/contracts";
import { expect, type Page } from "@playwright/test";
import {
  center,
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

const owner = "01994860-38b2-7123-8316-78234be12230";
const fieldsPath = viewsPath.replace(/\/views$/, "/fields");
const id = (number: number) => `01994860-38b2-7123-8316-${number.toString().padStart(12, "0")}`;
const field = (number: number, title: string, order: number): FieldDto => ({
  id: id(number),
  projectId: task.projectId,
  title,
  order,
  type: "text",
  unit: null,
  revision: initialRevision,
  createdAt: task.createdAt,
  updatedAt: task.updatedAt,
});
const team = field(102, "Team", 0);
const note = field(101, "Notes", 1);
const stage = { ...field(103, "Stage", 2), type: "singleSelect" as const };
const ready = { id: id(104), name: "Ready", color: [0, 1, 2], description: "" };
const savedFilter = "status:todo";

function fieldCell(page: Page, taskId: string, fieldId: string) {
  return page
    .locator(`[data-view-task="${taskId}"], [data-board-card="${taskId}"]`)
    .locator(`[data-view-field="${fieldId}"]`);
}

function projection(page: Page, viewId: string, timeout = 15000) {
  return page.waitForRequest(
    (request) => new URL(request.url()).pathname === `${viewsPath}/${viewId}/field-values`,
    { timeout }
  );
}

async function openProjection(page: Page, url: string, viewId: string, timeout = 15000) {
  await Promise.all([projection(page, viewId, timeout), page.goto(url)]);
}

async function fixture(page: Page, layout: "table" | "board" = "table", custom = false) {
  await setup(page, layout);
  const path = `${viewsPath}/${viewIds[layout]}`;
  const view = projectViews(task.projectId).find((item) => item.layout === layout);
  if (!view) throw new Error("Missing fixture view");
  const state = {
    view: { ...view, boardColumnFieldId: custom ? stage.id : null },
    fields: [team, note, stage],
    tasks: [{ ...task }],
    requests: [] as { ids: string[]; filter: string | null }[],
    writes: [] as PatchViewRequest[],
    value: "Garden Crew",
    adjust: (_data: ViewValuesDto, _headers: Record<string, string>, _read: number) => {},
    beforeReply: (_filter: string | null) => Promise.resolve(),
  };
  await page.route(`${viewsPath}?*`, (route) => {
    const items = projectViews(task.projectId).map((row) =>
      row.id === state.view.id ? state.view : row
    );
    return route.fulfill({ json: { items, total: items.length } });
  });
  await page.route(`${fieldsPath}?*`, (route) =>
    route.fulfill({ json: { items: state.fields, total: state.fields.length } })
  );
  await page.route(path, (route) => {
    const request = route.request();
    expect(request.method()).toBe("PATCH");
    const input: PatchViewRequest = request.postDataJSON();
    state.writes.push(input);
    if (request.headers()["if-match"] !== `"${state.view.revision}"`)
      return route.fulfill({ status: 412 });
    state.view = {
      ...state.view,
      ...input,
      visibleFieldIds:
        input.layout === "roadmap" ? [] : (input.visibleFieldIds ?? state.view.visibleFieldIds),
      tableColumns:
        input.layout && input.layout !== "table"
          ? []
          : (input.tableColumns ?? state.view.tableColumns),
      revision: String(BigInt(state.view.revision) + 1n),
    } satisfies ViewDto;
    return route.fulfill({
      headers: { ETag: `"${state.view.revision}"` },
      json: { data: state.view },
    });
  });
  for (const suffix of ["tasks", "board-tasks", "roadmap-tasks"]) {
    await page.route(`${path}/${suffix}?*`, (route) => {
      const offset = Number(new URL(route.request().url()).searchParams.get("offset"));
      const total = state.tasks.length;
      const rows = state.tasks.slice(offset, offset + 100);
      return route.fulfill({
        headers: { "X-View-Revision": state.view.revision },
        json:
          suffix === "board-tasks"
            ? {
                data: {
                  fieldId: stage.id,
                  fieldRevision: stage.revision,
                  source: { type: "singleSelect", options: [ready] },
                  items: rows.map((task) => ({ task, columnId: ready.id })),
                  total,
                },
              }
            : suffix === "roadmap-tasks"
              ? { items: [], total: 0 }
              : { items: rows, total },
      });
    });
  }
  await page.route(`${path}/wip-limits?*`, (route) =>
    route.fulfill({ headers: { ETag: `"${state.view.revision}"` }, json: { items: [], total: 0 } })
  );
  await page.route(`${path}/field-values?*`, async (route) => {
    const url = new URL(route.request().url());
    const ids = url.searchParams.get("taskIds")?.split(",") ?? [];
    const filter = url.searchParams.get("filter");
    expect(route.request().headers()["x-milestones-owner"]).toBe(owner);
    state.requests.push({ ids, filter });
    const fields = state.fields.filter(({ id }) => state.view.visibleFieldIds.includes(id));
    const data: ViewValuesDto = {
      fields,
      boardFieldRevision: custom ? stage.revision : null,
      items: ids.map((id) => {
        const row = state.tasks.find((task) => task.id === id);
        if (!row) throw new Error("Unexpected task in projection");
        return {
          taskId: id,
          taskRevision: row.revision,
          values: fields.map((field) => (field.id === note.id ? null : state.value)),
        };
      }),
    };
    const headers = { "X-View-Revision": state.view.revision, "X-Milestones-Owner": owner };
    state.adjust(data, headers, state.requests.length);
    await state.beforeReply(filter);
    return route.fulfill({ headers, json: { data } });
  });
  return { state, url: `${projectUrl}/${view.id}` };
}

async function editor(page: Page) {
  await openDisplay(page);
  await page.getByRole("button", { name: "Edit View", exact: true }).click();
  return page.getByRole("dialog", { name: "Edit View" });
}

test("saves, discards and clears visible Table fields by keyboard", async ({ page }) => {
  test.setTimeout(60_000);
  const { state, url } = await fixture(page);
  const cell = (fieldId: string) => fieldCell(page, task.id, fieldId);
  await page.goto(url);
  await expect(page.getByRole("button", { name: task.title, exact: true })).toBeVisible();
  expect(state.requests).toEqual([]);
  const firstEdit = await editor(page);
  const choices = firstEdit.getByRole("group", { name: "Visible Fields" });
  const selectTeam = choices.getByRole("checkbox", { name: "Team", exact: true });
  await expect(selectTeam).not.toBeChecked();
  await selectTeam.press("Space");
  await expect(firstEdit.getByRole("status")).toHaveText("Unsaved changes");
  await firstEdit.getByRole("button", { name: "Discard" }).click();
  expect(state.writes).toEqual([]);
  expect(state.requests).toEqual([]);

  const edit = await editor(page);
  await expect(selectTeam).not.toBeChecked();
  await selectTeam.press("Space");
  await choices.getByRole("checkbox", { name: "Notes" }).press("Space");
  expect(
    (await new AxeBuilder({ page }).include(".view-field-settings").analyze()).violations
  ).toEqual([]);
  await edit.getByRole("button", { name: "Save Changes" }).press("Enter");
  await expect(cell(team.id).getByText(state.value, { exact: true })).toBeVisible();
  await expect(cell(note.id).getByText("—", { exact: true })).toBeVisible();
  await expect(
    page.locator(".project-table .dashboard-labels span").allTextContents()
  ).resolves.toEqual(["Task", "Priority", "Status", "Due", "Team", "Notes"]);
  expect((await new AxeBuilder({ page }).include(".project-table").analyze()).violations).toEqual(
    []
  );
  expect(state.writes).toEqual([{ visibleFieldIds: [note.id, team.id] }]);

  await openPlanning(page, () => page.reload());
  await expect(cell(team.id).getByText(state.value, { exact: true })).toBeVisible();
  await editor(page);
  await expect(selectTeam).toBeChecked();
  await selectTeam.press("Space");
  await choices.getByRole("checkbox", { name: "Notes" }).press("Space");
  const count = state.requests.length;
  await edit.getByRole("button", { name: "Save Changes" }).press("Enter");
  await expect(edit).toBeHidden();
  await expect(page.getByRole("button", { name: "Edit View", exact: true })).toBeEnabled();
  await expect(cell(team.id)).toHaveCount(0);
  await expect(page.getByText(state.value, { exact: true })).toHaveCount(0);
  expect(state.requests).toHaveLength(count);
  expect(state.writes.at(-1)).toEqual({ visibleFieldIds: [] });
});

test("rebases local checkboxes after a stale edit without overwriting unrelated selections", async ({
  page,
}) => {
  const { state, url } = await fixture(page);
  await page.goto(url);
  const edit = await editor(page);
  await edit.getByRole("checkbox", { name: "Team" }).check();
  state.view = { ...state.view, revision: "2", visibleFieldIds: [note.id] };
  const save = edit.getByRole("button", { name: "Save Changes" });
  await save.click();
  await expect(edit.getByRole("alert")).toHaveText(
    "The view changed. Refresh to review your changes."
  );
  await edit.getByRole("button", { name: "Refresh" }).click();
  await expect(edit.getByRole("checkbox", { name: "Team" })).toBeChecked();
  await expect(edit.getByRole("checkbox", { name: "Notes" })).toBeChecked();
  await save.click();
  await expect(fieldCell(page, task.id, team.id)).toBeVisible();
  expect(state.writes).toEqual([
    { visibleFieldIds: [team.id] },
    { visibleFieldIds: [note.id, team.id] },
  ]);
  await editor(page);
  await edit.getByRole("combobox", { name: "Layout" }).selectOption("roadmap");
  await expect(edit.getByRole("group", { name: "Visible Fields" })).toHaveCount(0);
  await save.click();
  await expect(page.getByRole("group", { name: "Roadmap scale" })).toBeVisible();
  expect(state.writes.at(-1)).toEqual({ layout: "roadmap" });
});

test("deduplicates near-viewport tasks and bounds the projection by both tasks and cells", async ({
  page,
}) => {
  test.setTimeout(90_000);
  const { state, url } = await fixture(page);
  state.fields = Array.from({ length: 100 }, (_, order) =>
    field(order + 200, `Field ${order}`, order)
  );
  state.tasks = Array.from({ length: 220 }, (_, order) => ({
    ...task,
    id: id(1000 + order),
    title: `Task ${order}`,
    order,
  }));
  state.view = { ...state.view, visibleFieldIds: state.fields.map(({ id }) => id) };
  await openProjection(page, url, state.view.id, 30000);
  await expect(fieldCell(page, state.tasks[0].id, state.fields[0].id)).toBeVisible();
  await expect.poll(() => state.requests.length).toBeGreaterThan(1);
  const last = state.tasks.at(-1);
  if (!last) throw new Error("Expected tasks");
  expect(state.requests.flatMap(({ ids }) => ids)).not.toContain(last.id);
  const lastTask = page.getByRole("button", { name: last.title, exact: true });
  await Promise.all([
    page.waitForResponse(
      (response) => {
        const requestUrl = new URL(response.url());
        return (
          response.ok() &&
          requestUrl.pathname === `${viewsPath}/${state.view.id}/field-values` &&
          requestUrl.searchParams.get("taskIds")?.split(",").includes(last.id)
        );
      },
      { timeout: 30000 }
    ),
    lastTask.scrollIntoViewIfNeeded(),
  ]);
  await expect(lastTask).toBeInViewport();
  await expect(fieldCell(page, last.id, state.fields[0].id)).toBeVisible();
  const requested = state.requests.flatMap(({ ids }) => ids);
  expect(requested.length).toBeLessThan(state.tasks.length);
  expect(new Set(requested).size).toBe(requested.length);
  for (const { ids } of state.requests)
    expect(ids.length * state.fields.length).toBeLessThanOrEqual(400);
});

test("discards an old filter response and distinguishes an empty override from the default", async ({
  page,
}) => {
  const { state, url } = await fixture(page);
  state.view = { ...state.view, filter: savedFilter, visibleFieldIds: [team.id] };
  const first = Promise.withResolvers<void>();
  state.beforeReply = (filter) => (filter === null ? first.promise : Promise.resolve());
  state.value = "Old Snapshot";
  await page.goto(url);
  await expect.poll(() => state.requests.length).toBe(1);
  state.value = "Current Snapshot";
  await page.getByRole("button", { name: "Clear", exact: true }).click();
  await expect(fieldCell(page, task.id, team.id).getByText("Current Snapshot")).toBeVisible();
  first.resolve();
  await expect(page.getByText("Old Snapshot", { exact: true })).toHaveCount(0);
  expect(state.requests.map(({ filter }) => filter)).toEqual([null, ""]);
});

test("clears earlier values if a later batch changes field metadata", async ({ page }) => {
  const { state, url } = await fixture(page);
  state.fields = Array.from({ length: 100 }, (_, order) =>
    field(order + 300, `Field ${order}`, order)
  );
  state.tasks = Array.from({ length: 20 }, (_, order) => ({
    ...task,
    id: id(1000 + order),
    title: `Task ${order}`,
    order,
  }));
  state.view = { ...state.view, visibleFieldIds: state.fields.map(({ id }) => id) };
  const second = Promise.withResolvers<void>();
  state.adjust = (data, _headers, read) => {
    if (read === 2) data.fields[0] = { ...data.fields[0], title: "Changed Field", revision: "2" };
  };
  state.beforeReply = () => (state.requests.length === 2 ? second.promise : Promise.resolve());
  await openProjection(page, url, state.view.id);
  await expect.poll(() => state.requests.length).toBe(2);
  await expect(page.getByText(state.value, { exact: true }).first()).toBeVisible();
  second.resolve();
  await expect(page.getByRole("alert")).toContainText("Couldn’t load visible fields.");
  await expect(page.getByText(state.value, { exact: true })).toHaveCount(0);
  expect(state.requests).toHaveLength(2);
});

test("rejects a stale task revision and reloads values on reconnect", async ({ page }) => {
  const { state, url } = await fixture(page);
  state.view = { ...state.view, visibleFieldIds: [team.id] };
  state.adjust = (data, _headers, read) => {
    if (read === 1) data.items[0].taskRevision = "1";
  };
  await openProjection(page, url, state.view.id);
  await expect(page.getByRole("alert")).toContainText("Couldn’t load visible fields.");
  await expect(page.getByText(state.value, { exact: true })).toHaveCount(0);
  await page.getByRole("button", { name: "Refresh View" }).click();
  await expect(fieldCell(page, task.id, team.id).getByText(state.value)).toBeVisible();
  await page.evaluate(() => window.dispatchEvent(new Event("offline")));
  await expect(page.getByText(state.value, { exact: true })).toHaveCount(0);
  state.value = "Crew After Reconnect";
  await page.evaluate(() => window.dispatchEvent(new Event("online")));
  await expect(fieldCell(page, task.id, team.id).getByText(state.value)).toBeVisible();
});

test("clears the workspace and discards a late projection from the expired account", async ({
  page,
}) => {
  const { state, url } = await fixture(page);
  const reply = Promise.withResolvers<void>();
  state.view = { ...state.view, visibleFieldIds: [team.id] };
  state.beforeReply = () => reply.promise;
  await openProjection(page, url, state.view.id);
  await expect.poll(() => state.requests.length).toBe(1);
  await page.route("**/web/api/auth/me", (route) => route.fulfill({ status: 401 }));
  const views = page.getByRole("navigation", { name: "Views" });
  const stale = page.waitForResponse(
    (response) =>
      response.ok() &&
      new URL(response.url()).pathname === `${viewsPath}/${state.view.id}/field-values`,
    { timeout: 15000 }
  );
  try {
    await Promise.all([
      page.waitForResponse(
        (response) => response.url().endsWith("/web/api/auth/me") && response.status() === 401,
        { timeout: 15000 }
      ),
      page.evaluate(() => window.dispatchEvent(new Event("focus"))),
    ]);
    await expect(views).toHaveCount(0);
  } finally {
    reply.resolve();
  }
  await (await stale).finished();
  await expect(views).toHaveCount(0);
  await expect(page.getByText(state.value, { exact: true })).toHaveCount(0);
});

test("a status Board keeps its card and field controls independently keyboard accessible", async ({
  page,
}) => {
  const { state, url } = await fixture(page, "board");
  state.view = { ...state.view, visibleFieldIds: [team.id] };
  await page.goto(url);
  const card = page.locator(`[data-board-card="${task.id}"]`);
  await expect(card.getByText(state.value, { exact: true })).toBeVisible();
  await expect(card.getByRole("button", { name: task.title, exact: true })).toBeEnabled();
  await card.getByRole("button", { name: `Edit Fields for ${task.title}` }).press("Enter");
  await expect(card.getByRole("group", { name: `Custom Fields for ${task.title}` })).toBeFocused();
  expect((await new AxeBuilder({ page }).include(".board").analyze()).violations).toEqual([]);
});

test.describe("on a touch screen", () => {
  test.use({ hasTouch: true, isMobile: true, viewport: { width: 390, height: 844 } });

  test("checks the custom Board column revision and clamps the layout to phone width", async ({
    page,
  }) => {
    const { state, url } = await fixture(page, "board", true);
    state.view = { ...state.view, visibleFieldIds: [team.id] };
    state.adjust = (data, _headers, read) => {
      if (read === 1) data.boardFieldRevision = "1";
    };
    state.value = `${"a".repeat(159)}…`;
    await openProjection(page, url, state.view.id);
    await expect(page.getByRole("alert")).toContainText("Couldn’t load visible fields.");
    await page.getByRole("button", { name: "Refresh View" }).tap();
    const card = page
      .getByRole("region", { name: "Ready", exact: true })
      .locator(`[data-board-card="${task.id}"]`);
    await expect(card.getByText(state.value, { exact: true })).toBeVisible();
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(
      390
    );
    await card.getByRole("button", { name: `Edit Fields for ${task.title}` }).tap();
    await expect(
      card.getByRole("group", { name: `Custom Fields for ${task.title}` })
    ).toBeVisible();
    await expect(page.locator(".drag-preview")).toHaveCount(0);
  });
});

const resizeGrip = (page: Page, title: string) =>
  page.getByRole("slider", { name: `Resize ${title} column` });

const resizeColumns = (page: Page) => page.getByRole("button", { name: "Resize Columns" });
const saveWidths = (page: Page) => page.getByRole("button", { name: "Save Widths" });
const tableHeading = (page: Page, title: string) =>
  page.locator(".dashboard-labels .table-column-heading").filter({ hasText: title });

async function previewWidth(page: Page, title: string, delta: number) {
  const grip = resizeGrip(page, title);
  await grip.scrollIntoViewIfNeeded();
  const box = await grip.boundingBox();
  if (!box) throw new Error("Resize grip is hidden");
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.down();
  await page.mouse.move(box.x + box.width / 2 + delta, box.y + box.height / 2, { steps: 6 });
}

test("previews, discards, saves and resets aligned Table column widths", async ({ page }) => {
  test.setTimeout(60_000);
  const { state, url } = await fixture(page);
  state.view = { ...state.view, visibleFieldIds: [team.id], tableColumnWidths: { status: 172 } };
  await page.goto(url);
  await openDisplay(page);
  await resizeColumns(page).click();
  const title = tableHeading(page, "Task");
  const titleCell = page.locator("[data-task-row] > .task-cell");
  const teamCell = fieldCell(page, task.id, team.id);
  const titleStart = Number(await resizeGrip(page, "Task").inputValue());
  await previewWidth(page, "Task", 80);
  await expect(title).toHaveCSS("width", `${titleStart + 80}px`);
  await expect(titleCell).toHaveCSS("width", `${titleStart + 80}px`);
  expect(state.writes).toEqual([]);
  await page.keyboard.press("Escape");
  await page.mouse.up();
  await expect(title).toHaveCSS("width", `${titleStart}px`);
  await expect(saveWidths(page)).toHaveCount(0);

  await previewWidth(page, "Task", 80);
  await page.mouse.up();
  await expect(page.getByText("Unsaved column widths", { exact: true })).toBeVisible();
  await page.getByRole("button", { name: "Discard", exact: true }).click();
  await expect(title).toHaveCSS("width", `${titleStart}px`);
  expect(state.writes).toEqual([]);

  await previewWidth(page, "Task", 80);
  await page.mouse.up();
  await resizeGrip(page, "Team").press("Home");
  await expect(resizeGrip(page, "Team")).toHaveValue("88");
  await resizeGrip(page, "Team").press("ArrowRight");
  await expect(tableHeading(page, "Team")).toHaveCSS("width", "104px");
  await expect(teamCell).toHaveCSS("width", "104px");
  expect((await new AxeBuilder({ page }).include(".project-table").analyze()).violations).toEqual(
    []
  );
  await saveWidths(page).press("Enter");
  await expect(saveWidths(page)).toHaveCount(0);
  expect(state.writes).toEqual([
    { tableColumnWidths: { status: 172, title: titleStart + 80, [team.id]: 104 } },
  ]);
  await page.reload();
  await expect(titleCell).toHaveCSS("width", `${titleStart + 80}px`);
  await expect(teamCell).toHaveCSS("width", "104px");

  await openDisplay(page);
  await resizeColumns(page).click();
  await page.getByRole("button", { name: "Reset Widths" }).click();
  await saveWidths(page).click();
  await expect(saveWidths(page)).toHaveCount(0);
  expect(state.writes.at(-1)).toEqual({ tableColumnWidths: {} });
  await page.reload();
  await expect(titleCell).toHaveCSS("width", `${titleStart}px`);
});

test("reloads newer widths after a stale Table edit without overwriting them", async ({ page }) => {
  const { state, url } = await fixture(page);
  await page.goto(url);
  await openDisplay(page);
  await resizeColumns(page).click();
  await resizeGrip(page, "Priority").press("ArrowRight");
  state.view = { ...state.view, revision: "2", tableColumnWidths: { status: 230 } };
  await saveWidths(page).click();
  await expect(page.getByText("The saved view changed.", { exact: false })).toBeVisible();
  await expect(saveWidths(page)).toHaveCount(0);
  await page.getByRole("button", { name: "Reload Widths" }).click();
  await expect(resizeGrip(page, "Status")).toHaveValue("230");
  await expect(resizeGrip(page, "Priority")).toHaveValue("112");
  await resizeGrip(page, "Priority").press("ArrowRight");
  await saveWidths(page).click();
  await expect(saveWidths(page)).toHaveCount(0);
  expect(state.writes).toEqual([
    { tableColumnWidths: { priority: 128 } },
    { tableColumnWidths: { status: 230, priority: 128 } },
  ]);
});

test("keeps compact rows on narrow screens and scrolls the resizing grid locally", async ({
  page,
}) => {
  const { state, url } = await fixture(page);
  state.tasks = [];
  state.view = { ...state.view, visibleFieldIds: [team.id], tableColumnWidths: { title: 460 } };
  await page.setViewportSize({ width: 390, height: 844 });
  await Promise.all([
    page.waitForResponse(
      (response) =>
        response.ok() && new URL(response.url()).pathname === `${viewsPath}/${state.view.id}/tasks`,
      { timeout: 15000 }
    ),
    page.goto(url),
  ]);
  await expect(page.getByText("No tasks yet", { exact: true })).toBeVisible();
  await expect(tableHeading(page, "Task")).toBeHidden();
  await openDisplay(page);
  await resizeColumns(page).click();
  await expect(tableHeading(page, "Task")).toHaveCSS("width", "460px");
  const grip = resizeGrip(page, "Task");
  await grip.scrollIntoViewIfNeeded();
  const { x, y } = await center(grip);
  const touch = await page.context().newCDPSession(page);
  await touch.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  await touch.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x, y }] });
  await touch.send("Input.dispatchTouchEvent", {
    type: "touchMove",
    touchPoints: [{ x: x - 40, y }],
  });
  await touch.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  await expect(tableHeading(page, "Task")).toHaveCSS("width", "420px");

  await resizeGrip(page, "Team").press("End");
  await expect(resizeGrip(page, "Team")).toHaveValue("960");
  await expect(tableHeading(page, "Team")).toHaveCSS("width", "960px");
  const dimensions = await page.getByRole("region", { name: "Task Table" }).evaluate((table) => ({
    localOverflow: table.scrollWidth - table.clientWidth,
    pageOverflow: document.documentElement.scrollWidth - innerWidth,
  }));
  expect(dimensions.localOverflow).toBeGreaterThan(960);
  expect(dimensions.pageOverflow).toBe(0);
  await page.getByRole("button", { name: "Discard", exact: true }).click();
  await openDisplay(page);
  await resizeColumns(page).click();
  await expect(tableHeading(page, "Task")).toBeHidden();
});

test("saves Table column visibility and order with aligned widths and grouping", async ({
  page,
}) => {
  test.setTimeout(60_000);
  const { state, url } = await fixture(page);
  state.view = {
    ...state.view,
    tableGrouping: "status",
    visibleFieldIds: [note.id, team.id],
    tableColumnWidths: { priority: 146, [team.id]: 210 },
  };
  const headings = page.locator(".project-table .dashboard-labels > span");
  await openProjection(page, url, state.view.id);
  await expect(headings).toHaveText(["Task", "Priority", "Status", "Due", "Team", "Notes"]);
  const dialog = await editor(page);
  const fields = dialog.getByRole("group", { name: "Visible Fields" });
  const checkbox = (name: string) => fields.getByRole("checkbox", { name, exact: true });
  await expect(checkbox("Task")).toBeDisabled();
  await checkbox("Status").press("Space");
  await dialog.getByRole("button", { name: "Discard", exact: true }).click();
  expect(state.writes).toEqual([]);
  await expect(headings).toHaveText(["Task", "Priority", "Status", "Due", "Team", "Notes"]);

  await editor(page);
  await checkbox("Priority").press("Space");
  await checkbox("Notes").press("Space");
  const earlier = fields.getByRole("button", { name: "Move Team earlier" });
  await earlier.press("Enter");
  await earlier.press("Enter");
  await earlier.press("Enter");
  await expect(earlier).toBeDisabled();
  expect(
    (await new AxeBuilder({ page }).include(".view-field-settings").analyze()).violations
  ).toEqual([]);
  await dialog.getByRole("button", { name: "Save Changes" }).press("Enter");
  await expect(headings).toHaveText(["Team", "Task", "Status", "Due"]);
  expect(state.writes).toEqual([
    { visibleFieldIds: [team.id], tableColumns: [team.id, "title", "status", "due", note.id] },
  ]);
  const first = page.locator("[data-task-row] > :first-child");
  await expect(first).toHaveAttribute("data-view-field", team.id);
  await expect(first).toHaveCSS("width", "210px");
  await expect(headings.first()).toHaveCSS("width", "210px");
  await expect(page.getByLabel("Group Rows By")).toHaveValue("status");

  await Promise.all([projection(page, state.view.id), page.reload()]);
  await expect(headings).toHaveText(["Team", "Task", "Status", "Due"]);
  await editor(page);
  await checkbox("Priority").press("Space");
  await dialog.getByRole("button", { name: "Save Changes" }).click();
  await expect(headings).toHaveText(["Team", "Task", "Status", "Due", "Priority"]);
  await expect(headings.last()).toHaveCSS("width", "146px");

  await page.setViewportSize({ width: 390, height: 844 });
  await expect(page.getByRole("button", { name: task.title, exact: true })).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(390);
});

test("reviews a concurrent Table column change without losing an unrelated view rename", async ({
  page,
}) => {
  const { state, url } = await fixture(page);
  await page.goto(url);
  const dialog = await editor(page);
  const fields = dialog.getByRole("group", { name: "Visible Fields" });
  const save = dialog.getByRole("button", { name: "Save Changes" });
  await fields.getByRole("button", { name: "Move Priority earlier" }).press("Enter");
  await dialog.getByLabel("View Name").fill("Renamed Table");
  state.view = { ...state.view, revision: "2", tableColumns: ["status", "title"] };
  await save.click();
  await expect(dialog.getByRole("alert")).toHaveText(
    "The view changed. Refresh to review your changes."
  );
  await dialog.getByRole("button", { name: "Refresh" }).click();
  await expect(dialog.getByRole("alert")).toContainText("The saved columns changed.");
  await expect(fields.getByRole("checkbox", { name: "Priority", exact: true })).not.toBeChecked();
  await expect(dialog.getByLabel("View Name")).toHaveValue("Renamed Table");
  await save.click();
  await expect(dialog).toHaveCount(0);
  await expect(page.locator(".project-table .dashboard-labels > span")).toHaveText([
    "Status",
    "Task",
  ]);
  expect(state.writes).toEqual([
    { title: "Renamed Table", tableColumns: ["priority", "title", "status", "due"] },
    { title: "Renamed Table" },
  ]);
});
