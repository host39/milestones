import AxeBuilder from "@axe-core/playwright";
import type { FieldDto, FieldValueDto } from "@milestones/contracts";
import { expect, type Page } from "@playwright/test";
import {
  center,
  companion,
  initialRevision,
  projectUrl,
  setup,
  task,
  viewsPath,
} from "./fixtures/order";
import { test } from "./fixtures/test";
import { projectViews, viewIds } from "./fixtures/views";

const project = viewsPath.replace(/\/views$/, "");
const fieldsPath = `${project}/fields`;
const valuePath = `${project}/tasks/${task.id}/fields`;
const tag = (revision: string) => `"${revision}"`;
const next = (revision: string) => String(BigInt(revision) + 1n);
const id = (number: number) => `01994860-38b2-7123-8316-78234be122${number}`;
const fields: FieldDto[] = (
  [
    ["text", "Notes"],
    ["number", "Distance"],
    ["date", "Release"],
    ["singleSelect", "Stage"],
    ["iteration", "Cycle"],
  ] satisfies [FieldDto["type"], string][]
).map(([type, title], order) => ({
  id: id(66 + order),
  projectId: task.projectId,
  revision: initialRevision,
  type,
  title,
  order,
  unit: type === "number" ? "km" : null,
  createdAt: task.createdAt,
  updatedAt: task.updatedAt,
}));
const stage = fields[3];
const cycle = fields[4];
const ready = { id: id(80), name: "Ready", color: [0, 1, 2], description: "" };
const iteration = {
  id: id(81),
  ordinal: 1,
  firstDate: "2028-02-01",
  lastDate: "2028-02-07",
  durationDays: 7,
  name: "Pilot",
};

function trigger(page: Page, title = task.title) {
  return page.getByRole("button", { name: `Edit Fields for ${title}`, exact: true });
}

function editor(page: Page) {
  return page.getByRole("group", { name: `Custom Fields for ${task.title}` });
}

function matches(headers: Record<string, string>, taskRevision: string, fieldRevision: string) {
  return headers["if-match"] === tag(taskRevision) && headers["x-field-revision"] === fieldRevision;
}

async function fixture(page: Page, layout: "table" | "board", custom = false) {
  const server = await setup(page, layout);
  const rows = fields.map((field) => ({ ...field }));
  const state = {
    reads: [] as string[],
    lists: 0,
    writes: [] as (FieldValueDto | null)[],
    values: new Map<string, FieldValueDto>(),
    ambiguous: false,
  };
  if (custom) {
    await page.route(`${viewsPath}?*`, (route) => {
      const items = projectViews(task.projectId).map((view) =>
        view.id === viewIds.board
          ? { ...view, revision: server.revision, boardColumnFieldId: stage.id }
          : view
      );
      return route.fulfill({ json: { items, total: items.length } });
    });
    await page.route(`${viewsPath}/${viewIds.board}/board-tasks?*`, (route) =>
      route.fulfill({
        headers: { "X-View-Revision": server.revision },
        json: {
          data: {
            fieldId: stage.id,
            fieldRevision: rows[3].revision,
            source: { type: "singleSelect", options: [ready] },
            total: 1,
            items: [{ task: server.task, columnId: state.values.get(stage.id)?.value ?? null }],
          },
        },
      })
    );
  }
  await page.route(`${fieldsPath}?*`, (route) => {
    state.lists++;
    expect(route.request().method()).toBe("GET");
    expect(new URL(route.request().url()).searchParams.get("limit")).toBe("100");
    return route.fulfill({ json: { items: rows, total: rows.length } });
  });
  await page.route(`${fieldsPath}/${stage.id}/options`, (route) =>
    route.fulfill({
      headers: { ETag: tag(rows[3].revision) },
      json: { data: { options: [ready] } },
    })
  );
  await page.route(`${fieldsPath}/${cycle.id}/iterations?*`, (route) =>
    route.fulfill({
      headers: { ETag: tag(rows[4].revision) },
      json: { items: [iteration], total: 1 },
    })
  );
  await page.route(`${valuePath}/*`, (route) => {
    const request = route.request();
    const field = rows.find((item) => request.url().endsWith(`/${item.id}`));
    if (!field) throw new Error("Unexpected field request");
    const method = request.method();
    if (method === "GET") {
      state.reads.push(field.id);
      return route.fulfill({
        headers: { ETag: tag(server.task.revision) },
        json: { data: state.values.get(field.id) ?? null },
      });
    }
    expect(["PUT", "DELETE"]).toContain(method);
    expect(request.headers()["x-milestones-csrf"]).toBeUndefined();
    const value: FieldValueDto | null = method === "DELETE" ? null : request.postDataJSON();
    state.writes.push(value);
    if (!matches(request.headers(), server.task.revision, field.revision))
      return route.fulfill({ status: 412 });
    server.task = { ...server.task, revision: next(server.task.revision) };
    const headers = state.ambiguous ? {} : { ETag: tag(server.task.revision) };
    state.ambiguous = false;
    if (value) {
      state.values.set(field.id, value);
      return route.fulfill({ headers, json: { data: value } });
    }
    state.values.delete(field.id);
    return route.fulfill({ status: 204, headers });
  });
  const taskPage = `${viewsPath}/${viewIds[layout]}/${custom ? "board-tasks" : "tasks"}`;
  await Promise.all([
    page.waitForResponse(
      (response) => response.ok() && new URL(response.url()).pathname === taskPage,
      { timeout: 15000 }
    ),
    page.goto(`${projectUrl}/${viewIds[layout]}`),
  ]);
  return { state, server, rows };
}

test("edits typed Table values in the row and preserves bulk selection and reordering", async ({
  page,
}) => {
  test.setTimeout(60_000);
  const { state } = await fixture(page, "table");
  const edit = trigger(page);
  const group = editor(page);
  const picker = group.getByRole("combobox", { name: "Field", exact: true });
  const value = group.getByRole("spinbutton", { name: "Value", exact: true });
  const selectTasks = page.getByRole("button", { name: "Select Tasks" });
  await expect(edit).toBeEnabled();
  expect(state.lists).toBe(0);
  expect(state.reads).toEqual([]);
  await selectTasks.click();
  await expect(edit).toHaveCount(0);
  await expect(page.getByRole("checkbox", { name: `Select ${task.title}` })).toBeVisible();
  await page.getByRole("button", { name: "Cancel Selection" }).click();

  await edit.press("Enter");
  await expect(group).toBeFocused();
  await expect(group.locator("..")).toHaveAttribute("data-task-row", task.id);
  await expect(trigger(page, companion.title)).toBeDisabled();
  await expect(selectTasks).toHaveAttribute("aria-disabled", "true");
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await picker.selectOption({ label: "Distance" });
  await expect(value).toHaveAttribute("type", "number");
  await expect(group.getByText("Unit · km")).toBeVisible();
  expect(state.lists).toBe(1);
  expect(state.reads).toEqual([fields[1].id]);
  await value.fill("14.25");
  expect((await new AxeBuilder({ page }).include(".project-table").analyze()).violations).toEqual(
    []
  );
  await group.getByRole("button", { name: "Save Value" }).click();
  await expect(edit).toBeFocused();
  expect(state.writes).toEqual([{ type: "number", value: 14.25 }]);

  await edit.press("Enter");
  await picker.selectOption({ label: "Distance" });
  await expect(value).toHaveValue("14.25");
  await group.getByRole("button", { name: "Clear Value" }).click();
  await expect(edit).toBeFocused();
  expect(state.writes.at(-1)).toBeNull();
  await edit.press("Enter");
  await picker.selectOption({ label: "Notes" });
  const notes = group.getByRole("textbox", { name: "Value", exact: true });
  await notes.fill("Discard this draft");
  await notes.press("Escape");
  await expect(edit).toBeFocused();
  await page.getByRole("button", { name: `Move ${task.title}` }).press("ArrowDown");
  await expect(page.locator("[data-task-row]").first()).toHaveAttribute(
    "data-task-row",
    companion.id
  );
});

test("retains a stale draft and checks an ambiguous write before permitting a retry", async ({
  page,
}) => {
  const { state, server, rows } = await fixture(page, "table");
  const group = editor(page);
  const value = group.getByRole("textbox", { name: "Value", exact: true });
  const save = group.getByRole("button", { name: "Save Value" });
  const refresh = group.getByRole("button", { name: "Refresh" });
  await trigger(page).click();
  await group
    .getByRole("combobox", { name: "Field", exact: true })
    .selectOption({ label: "Notes" });
  await value.fill("Keep this draft");
  server.task.revision = next(server.task.revision);
  rows[0].revision = next(rows[0].revision);
  state.values.set(rows[0].id, { type: "text", value: "Another editor’s value" });
  await save.click();
  await expect(group.getByRole("alert")).toContainText("The field or task changed.");
  await expect(value).toHaveValue("Keep this draft");
  await expect(save).toBeDisabled();
  await refresh.click();
  await expect(group.getByText("Current Value · Another editor’s value")).toBeVisible();
  await expect(value).toHaveValue("Keep this draft");
  await expect(save).toBeEnabled();
  state.ambiguous = true;
  await save.click();
  await expect(group.getByRole("alert")).toContainText("Couldn’t confirm the update.");
  await refresh.click();
  await expect(group.getByText("Current Value · Keep this draft")).toBeVisible();
  await expect(save).toBeDisabled();
  expect(state.writes).toEqual(
    Array.from({ length: 2 }, () => ({ type: "text", value: "Keep this draft" }))
  );
  await group.getByRole("button", { name: "Cancel" }).click();
  await expect(trigger(page)).toBeFocused();
});

test("edits date and iteration values on status cards using the typed controls", async ({
  page,
}) => {
  const { state } = await fixture(page, "board");
  const group = editor(page);
  const picker = group.getByRole("combobox", { name: "Field", exact: true });
  const value = group.getByLabel("Value", { exact: true });
  const edit = trigger(page);
  await edit.click();
  await picker.selectOption({ label: "Release" });
  await expect(value).toHaveAttribute("type", "date");
  await value.fill("2028-02-05");
  await group.getByRole("button", { name: "Save Value" }).click();
  await expect(edit).toBeFocused();
  await edit.click();
  await picker.selectOption({ label: "Cycle" });
  await group.getByRole("combobox", { name: "Value", exact: true }).selectOption(iteration.id);
  await group.getByRole("button", { name: "Save Value" }).click();
  await expect(edit).toBeFocused();
  expect(state.writes).toEqual([
    { type: "date", value: "2028-02-05" },
    { type: "iteration", value: iteration.id },
  ]);
  expect(state.reads).toEqual([fields[2].id, cycle.id]);
});

test("moves a custom Board card after a field edit and returns focus to the new card", async ({
  page,
}) => {
  const { state } = await fixture(page, "board", true);
  const group = editor(page);
  const lane = (name: string) => page.getByRole("region", { name, exact: true });
  await expect(lane("No Value").locator(".inline-field-trigger")).toBeVisible();
  await trigger(page).click();
  await expect(group.locator("..")).toHaveAttribute("data-board-card", task.id);
  await expect(
    page.locator(".task-card .inline-field-trigger, .task-card .inline-field-editor")
  ).toHaveCount(0);
  await group
    .getByRole("combobox", { name: "Field", exact: true })
    .selectOption({ label: "Stage" });
  await group.getByRole("combobox", { name: "Value", exact: true }).selectOption(ready.id);
  await group.getByRole("button", { name: "Save Value" }).click();
  await expect(lane("Ready").locator(".inline-field-trigger")).toBeFocused();
  await trigger(page).click();
  await group
    .getByRole("combobox", { name: "Field", exact: true })
    .selectOption({ label: "Stage" });
  await group.getByRole("button", { name: "Clear Value" }).click();
  await expect(lane("No Value").locator(".inline-field-trigger")).toBeFocused();
  expect(state.writes).toEqual([{ type: "singleSelect", value: ready.id }, null]);
});

test("expires the workspace when the selected field value is unauthorized", async ({ page }) => {
  const { state } = await fixture(page, "table");
  await trigger(page).click();
  await page.route(`${valuePath}/${fields[0].id}`, (route) => route.fulfill({ status: 403 }));
  let rechecks = 0;
  await page.route("**/web/api/auth/me", (route) => {
    rechecks++;
    return route.fulfill({ status: 401 });
  });
  await editor(page)
    .getByRole("combobox", { name: "Field", exact: true })
    .selectOption({ label: "Notes" });
  await expect.poll(() => rechecks).toBeGreaterThan(0);
  await expect(editor(page)).toHaveCount(0);
  expect(state.writes).toEqual([]);
});

test.describe("on a touch screen", () => {
  test.use({ hasTouch: true, isMobile: true, viewport: { width: 390, height: 844 } });

  test("the field trigger does not start a Board card drag", async ({ page, context }) => {
    const { server } = await fixture(page, "board");
    const edit = trigger(page);
    await expect(edit).toBeVisible();
    const session = await context.newCDPSession(page);
    await session.send("Input.dispatchTouchEvent", {
      type: "touchStart",
      touchPoints: [await center(edit)],
    });
    await page.waitForTimeout(450);
    await expect(page.locator(".drag-preview")).toHaveCount(0);
    await session.send("Input.dispatchTouchEvent", { type: "touchCancel", touchPoints: [] });
    await edit.tap();
    await expect(editor(page)).toBeVisible();
    expect(server.writes).toEqual([]);
  });
});
