import AxeBuilder from "@axe-core/playwright";
import type { FieldDto, FieldValueDto } from "@milestones/contracts";
import { expect, type Page, type Route } from "@playwright/test";
import { initialRevision, projectUrl, setup, task, viewsPath } from "./fixtures/order";
import { openDisplay } from "./fixtures/screen";
import { test } from "./fixtures/test";
import { viewIds } from "./fixtures/views";

const board = `${projectUrl}/${viewIds.board}`;
const project = viewsPath.replace(/\/views$/, "");
const root = `${project}/tasks/${task.id}`;
const fields = `${project}/fields`;
const id = (index: number) => `01994860-38b2-7123-8316-78234be122${index}`;
const tag = (revision: string) => `"${revision}"`;
const next = (revision: string) => String(BigInt(revision) + 1n);
const button = (page: Page, name: string) => page.getByRole("button", { name, exact: true });
const refreshFields = (page: Page) =>
  page.getByRole("dialog", { name: "Project Fields" }).getByRole("button", { name: "Refresh" });
const label = (page: Page, name: string) => page.getByLabel(name, { exact: true });
const choice = (page: Page, name: string) => page.getByRole("combobox", { name, exact: true });
const stages = [{ id: id(63), name: "Draft", color: [0, 1, 2], description: "" }];
const first = {
  id: id(64),
  ordinal: 1,
  firstDate: "2028-01-01",
  lastDate: "2028-01-07",
  durationDays: 7,
  name: null,
};

function field(order: number, type: FieldDto["type"], title: string): FieldDto {
  return {
    projectId: task.projectId,
    id: id(order + 50),
    revision: initialRevision,
    title,
    type,
    unit: type === "number" ? "km" : null,
    order,
    createdAt: task.createdAt,
    updatedAt: task.updatedAt,
  };
}

function checkWrite(route: Route, method: string, revision: string) {
  const request = route.request();
  expect(request.method()).toBe(method);
  expect(request.headers()["x-milestones-csrf"]).toBeUndefined();
  expect(request.headers()["if-match"]).toBe(tag(revision));
}

async function fixture(page: Page) {
  const server = await setup(page);
  const rows = [
    field(0, "text", "Notes"),
    field(1, "number", "Distance"),
    field(2, "date", "Release"),
    field(3, "singleSelect", "Stage"),
    field(4, "iteration", "Cycle"),
  ];
  const state = {
    rows,
    server,
    reads: [] as string[],
    writes: [] as (FieldValueDto | null)[],
    lists: 0,
    values: new Map<string, FieldValueDto>(),
    reject: 0,
    badTask: false,
    foreign: false,
  };
  await page.route(`${fields}?*`, (route) => {
    state.lists++;
    expect(route.request().method()).toBe("GET");
    const items = state.foreign ? [{ ...rows[0], projectId: id(84) }] : rows;
    return route.fulfill({ json: { items, total: items.length } });
  });
  await page.route(root, (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    return route.fulfill({
      json: { data: state.badTask ? { ...server.task, id: id(81) } : server.task },
      headers: { ETag: tag(server.task.revision) },
    });
  });
  await page.route(`${root}/fields/*`, (route) => {
    const key = new URL(route.request().url()).pathname.split("/").at(-1);
    if (!key) throw new Error("Unknown field");
    const method = route.request().method();
    if (method === "GET") {
      state.reads.push(key);
      return route.fulfill({
        json: { data: state.values.get(key) ?? null },
        headers: { ETag: tag(server.task.revision) },
      });
    }
    expect(route.request().headers()["x-field-revision"]).toBe(
      rows.find((field) => field.id === key)?.revision
    );
    checkWrite(route, method === "DELETE" ? "DELETE" : "PUT", server.task.revision);
    const value: FieldValueDto | null = method === "DELETE" ? null : route.request().postDataJSON();
    state.writes.push(value);
    if (state.reject) return route.fulfill({ status: state.reject });
    if (value) state.values.set(key, value);
    else state.values.delete(key);
    server.task = { ...server.task, revision: next(server.task.revision) };
    const headers = { ETag: tag(server.task.revision) };
    return value
      ? route.fulfill({ headers, json: { data: value } })
      : route.fulfill({ status: 204, headers });
  });
  await page.route(`${fields}/${rows[3].id}/options`, (route) =>
    route.fulfill({ json: { data: { options: stages } }, headers: { ETag: tag(rows[3].revision) } })
  );
  await page.route(`${fields}/${rows[4].id}/iterations?*`, (route) =>
    route.fulfill({ json: { items: [first], total: 1 }, headers: { ETag: tag(rows[4].revision) } })
  );
  return state;
}

async function open(page: Page) {
  await page.goto(board);
  await button(page, task.title).click();
  await button(page, "Custom Fields").click();
}

test("creates and edits a Number field with separate project and field revisions", async ({
  page,
}) => {
  test.setTimeout(60_000);
  const { rows } = await fixture(page);
  const created = field(5, "number", "Mileage");
  await page.route(fields, (route) => {
    checkWrite(route, "POST", "12");
    expect(route.request().postDataJSON()).toEqual({
      type: "number",
      title: "Mileage",
      unit: "km",
    });
    rows.push(created);
    return route.fulfill({
      status: 201,
      json: { data: created },
      headers: { ETag: tag(created.revision) },
    });
  });
  await page.route(`${fields}/${created.id}`, (route) => {
    checkWrite(route, "PATCH", created.revision);
    expect(route.request().postDataJSON()).toEqual({ title: "Miles", unit: null, order: 1 });
    Object.assign(created, {
      title: "Miles",
      unit: null,
      order: 1,
      revision: next(created.revision),
    });
    return route.fulfill({ json: { data: created }, headers: { ETag: tag(created.revision) } });
  });
  await page.goto(board);
  await openDisplay(page);
  await button(page, "Project Fields").press("Enter");
  await label(page, "Field Name").fill("Mileage");
  await choice(page, "Field Type").selectOption("number");
  await label(page, "Unit").fill("km");
  await button(page, "Create Field").press("Enter");
  await expect(choice(page, "Field")).toHaveValue(created.id);
  await expect(button(page, "Save Field")).toBeDisabled();
  await label(page, "Field Name").fill("Miles");
  await label(page, "Order").fill("1");
  await label(page, "Unit").clear();
  await button(page, "Save Field").click();
  await expect(choice(page, "Field").locator("option:checked")).toHaveText("Miles");
  expect((await new AxeBuilder({ page }).include(".field-editor").analyze()).violations).toEqual(
    []
  );
});

test("loads one selected value, writes all five types, clears and resumes with the refreshed task", async ({
  page,
}) => {
  test.setTimeout(60_000);
  const state = await fixture(page);
  await page.goto(board);
  await button(page, task.title).click();
  const title = label(page, "Task title");
  await title.fill("Unsaved");
  await expect(button(page, "Custom Fields")).toBeDisabled();
  await title.fill(task.title);
  expect(state.lists).toBe(0);
  const values: FieldValueDto[] = [
    { type: "text", value: "Window\nseat" },
    { type: "number", value: -1.75 },
    { type: "date", value: "2028-02-29" },
    { type: "singleSelect", value: id(63) },
    { type: "iteration", value: id(64) },
  ];
  for (const [index, input] of values.entries()) {
    await button(page, "Custom Fields").click();
    await choice(page, "Field").selectOption(state.rows[index].id);
    const value = label(page, "Value");
    if (index > 2) await choice(page, "Value").selectOption(String(input.value));
    else await value.fill(String(input.value));
    await button(page, "Save Value").press("Enter");
    await expect(button(page, "Custom Fields")).toBeEnabled();
    expect(state.reads).toEqual(state.rows.slice(0, index + 1).map((item) => item.id));
  }
  await button(page, "Custom Fields").click();
  await choice(page, "Field").selectOption(state.rows[0].id);
  await expect(page.getByRole("textbox", { name: "Value", exact: true })).toHaveValue(
    "Window\nseat"
  );
  await expect(button(page, "Save Value")).toBeDisabled();
  await button(page, "Clear Value").click();
  await expect(button(page, "Custom Fields")).toBeEnabled();
  expect(state.writes).toEqual([...values, null]);
  await title.fill("New title");
  await button(page, "Save Changes").click();
  await expect
    .poll(() => state.server.statusWrites)
    .toEqual([{ input: { title: "New title" }, ifMatch: '"18"' }]);
});

test("preserves earlier text after a single-select conversion until explicitly cleared", async ({
  page,
}) => {
  const state = await fixture(page);
  const stage = state.rows[3];
  stage.revision = next(stage.revision);
  const earlier = "Note from the old type";
  state.values.set(stage.id, { type: "text", value: earlier });
  await open(page);
  await choice(page, "Field").selectOption(stage.id);
  const text = page.getByRole("textbox", { name: "Earlier Text", exact: true });
  await expect(text).toHaveValue(earlier);
  await expect(text).toHaveAttribute("readonly", "");
  await expect(button(page, "Save Value")).toHaveCount(0);

  await choice(page, "Field").selectOption(state.rows[0].id);
  await expect(text).toHaveCount(0);
  await choice(page, "Field").selectOption(stage.id);
  await expect(text).toHaveValue(earlier);
  expect(state.writes).toEqual([]);

  await button(page, "Clear Earlier Text").click();
  await expect(button(page, "Custom Fields")).toBeEnabled();
  expect(state.writes).toEqual([null]);
  expect(state.values.has(stage.id)).toBe(false);

  await button(page, "Custom Fields").click();
  await choice(page, "Field").selectOption(stage.id);
  await expect(choice(page, "Value")).toHaveValue("");
  await expect(text).toHaveCount(0);
});

test("preserves an unlisted task choice until it is explicitly cleared", async ({ page }) => {
  const state = await fixture(page);
  const stage = state.rows[3];
  stage.revision = next(stage.revision);
  const earlier = { type: "singleSelect", value: id(62) } as const;
  state.values.set(stage.id, earlier);

  await open(page);
  await choice(page, "Field").selectOption(stage.id);
  const clear = button(page, "Clear Earlier Choice");
  await expect(clear).toBeEnabled();
  await expect(button(page, "Save Value")).toHaveCount(0);
  await choice(page, "Field").selectOption(state.rows[0].id);
  await expect(clear).toHaveCount(0);
  await choice(page, "Field").selectOption(stage.id);
  await expect(clear).toBeEnabled();
  expect(state.values.get(stage.id)).toEqual(earlier);
  expect(state.writes).toEqual([]);

  await clear.click();
  await expect(button(page, "Custom Fields")).toBeEnabled();
  expect(state.writes).toEqual([null]);
  expect(state.values.has(stage.id)).toBe(false);

  await button(page, "Custom Fields").click();
  await choice(page, "Field").selectOption(stage.id);
  await expect(choice(page, "Value")).toHaveValue("");
  await expect(clear).toHaveCount(0);
});

for (const stale of ["task", "field"] as const) {
  test(`rejects earlier choice recovery when the ${stale} revision differs`, async ({ page }) => {
    const state = await fixture(page);
    const stage = state.rows[3];
    const earlier = { type: "singleSelect", value: id(62) } as const;
    state.values.set(stage.id, earlier);
    const options = stale === "field";
    const path = options ? `${fields}/${stage.id}/options` : `${root}/fields/${stage.id}`;
    const revision = options ? stage.revision : state.server.task.revision;
    await page.route(path, (route) =>
      route.fulfill({
        json: { data: options ? { options: stages } : earlier },
        headers: { ETag: tag(next(revision)) },
      })
    );

    await open(page);
    await choice(page, "Field").selectOption(stage.id);
    await expect(page.getByRole("alert")).toContainText("Couldn’t load the current fields.");
    await expect(button(page, "Clear Earlier Choice")).toHaveCount(0);
    expect(state.writes).toEqual([]);
  });
}

test("stale writes and unverified refreshed task IDs lock the draft until explicit reload", async ({
  page,
}) => {
  const state = await fixture(page);
  await open(page);
  await choice(page, "Field").selectOption(state.rows[0].id);
  await label(page, "Value").fill("Draft");
  state.reject = 412;
  await button(page, "Save Value").click();
  await expect(page.getByRole("alert")).toContainText("changed");
  await expect(button(page, "Save Value")).toBeDisabled();
  state.reject = 0;
  state.server.task = { ...task, revision: "27" };
  state.values.set(state.rows[0].id, { type: "text", value: "Current" });
  await page.locator(".field-editor").getByRole("button", { name: "Refresh" }).click();
  await expect(page.getByRole("textbox", { name: "Value", exact: true })).toHaveValue("Current");
  expect(state.writes).toHaveLength(1);
  state.badTask = true;
  await page.getByRole("textbox", { name: "Value", exact: true }).fill("Write once");
  await button(page, "Save Value").click();
  await expect(page.getByRole("alert")).toContainText("confirm");
  await expect(button(page, "Save Value")).toBeDisabled();
  state.badTask = false;
  state.server.task = { ...task, revision: "27" };
  await page.locator(".field-editor").getByRole("button", { name: "Refresh" }).click();
  await expect(page.getByRole("alert")).toContainText("Couldn’t refresh");
  state.server.task = { ...task, revision: "28" };
  await page.locator(".field-editor").getByRole("button", { name: "Refresh" }).click();
  await expect(page.getByRole("textbox", { name: "Value", exact: true })).toHaveValue("Write once");
  expect(state.writes).toHaveLength(2);
});

test("rejects foreign metadata, mismatched choices and archived projects", async ({ page }) => {
  const state = await fixture(page);
  state.foreign = true;
  await open(page);
  await expect(page.getByRole("alert")).toContainText("Refresh");
  expect(state.reads).toEqual([]);
  state.foreign = false;
  state.values.set(state.rows[3].id, {
    type: "singleSelect",
    value: stages[0].id.toUpperCase(),
  });
  await page.locator(".field-editor").getByRole("button", { name: "Refresh" }).click();
  await choice(page, "Field").selectOption(state.rows[3].id);
  await expect(page.getByRole("alert")).toContainText("Refresh");
  expect(state.writes).toEqual([]);
  state.server.archived = true;
  await page.reload();
  await expect(page.getByText(task.title, { exact: true })).toBeVisible();
  await expect(button(page, "Project Fields")).toHaveCount(0);
});

test.describe("phone fields", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });
  test("keeps task changes guarded offline and checks the value sheet with axe", async ({
    page,
  }) => {
    const state = await fixture(page);
    await page.goto(board);
    await button(page, task.title).tap();
    await button(page, "Custom Fields").tap();
    await choice(page, "Field").selectOption(state.rows[1].id);
    await label(page, "Value").fill("0");
    const save = button(page, "Save Value");
    await expect(save).toBeEnabled();
    expect((await save.boundingBox())?.height).toBeGreaterThanOrEqual(44);
    expect((await new AxeBuilder({ page }).include(".field-editor").analyze()).violations).toEqual(
      []
    );
    await page.evaluate(() => window.dispatchEvent(new Event("offline")));
    await expect(save).toBeDisabled();
    await page
      .locator(".field-editor form")
      .evaluate((form: HTMLFormElement) => form.requestSubmit());
    expect(state.writes).toEqual([]);
  });
});

test("adds and reorders options with stable IDs and rejects mixed field revisions", async ({
  page,
}) => {
  const { rows } = await fixture(page);
  const stage = rows[3];
  let options = stages;
  let mismatch = false;
  const fresh = { name: "Review", description: "Check work", color: [1, 2, 3] };
  await page.route(`${fields}/${stage.id}/options`, (route) => {
    if (route.request().method() !== "GET") {
      checkWrite(route, "PUT", stage.revision);
      expect(route.request().postDataJSON()).toEqual({ options: [fresh, ...stages] });
      options = [{ ...fresh, id: id(92) }, ...stages];
      stage.revision = next(stage.revision);
    }
    return route.fulfill({
      json: { data: { options } },
      headers: { ETag: tag(mismatch ? "5" : stage.revision) },
    });
  });
  await page.goto(board);
  await openDisplay(page);
  await button(page, "Project Fields").click();
  await choice(page, "Field").selectOption(stage.id);
  await button(page, "Options").click();
  await button(page, "Add Option").click();
  await label(page, "Option Name").fill(fresh.name);
  await label(page, "Description").fill(fresh.description);
  await label(page, "Color").fill("#010203");
  await button(page, "Move Up").click();
  await button(page, "Save Options").click();
  await expect(button(page, "Add Option")).toBeEnabled();
  await expect(button(page, "Save Options")).toBeDisabled();
  await expect(choice(page, "Option").locator("option")).toHaveText(["Review", "Draft"]);
  mismatch = true;
  await button(page, "Field").click();
  await button(page, "Options").click();
  await expect(page.getByRole("alert")).toContainText("Refresh");
  await expect(button(page, "Save Options")).toHaveCount(0);
});

test("saves an iteration batch, edits one cycle and opts into a cadence without implicit writes", async ({
  page,
}) => {
  test.setTimeout(60_000);
  await page.clock.setFixedTime(new Date("2028-01-05T12:00:00Z"));
  const { rows } = await fixture(page);
  const cycle = rows[4];
  const path = `${fields}/${cycle.id}/iterations`;
  const saved = {
    ...first,
    id: id(85),
    ordinal: 2,
    firstDate: "2028-01-10",
    lastDate: "2028-01-16",
    name: null as string | null,
  };
  const items: Array<Omit<typeof first, "name"> & { name: string | null }> = [first];
  let schedule: { durationDays: number; breakDays: number } | null = null;
  let writes = 0;
  const headers = () => ({ ETag: tag(cycle.revision) });
  await page.route(`${path}?*`, (route) =>
    route.fulfill({ json: { items, total: items.length }, headers: headers() })
  );
  await page.route(path, (route) => {
    checkWrite(route, "POST", cycle.revision);
    expect(route.request().postDataJSON()).toEqual({
      firstDate: saved.firstDate,
      durationDays: 7,
      breakDays: 2,
      count: 1,
    });
    writes++;
    cycle.revision = next(cycle.revision);
    items.push(saved);
    return route.fulfill({
      status: 201,
      json: { data: { iterations: [saved] } },
      headers: headers(),
    });
  });
  await page.route(`${path}/${first.id}`, (route) => {
    checkWrite(route, "PUT", cycle.revision);
    expect(route.request().postDataJSON()).toEqual({ name: "Launch", durationDays: 9 });
    writes++;
    items[0] = { ...first, name: "Launch", durationDays: 9, lastDate: "2028-01-09" };
    cycle.revision = next(cycle.revision);
    return route.fulfill({ json: { data: items[0] }, headers: headers() });
  });
  await page.route(`${path}/schedule`, (route) => {
    if (route.request().method() !== "GET") {
      checkWrite(route, "PUT", cycle.revision);
      expect(route.request().postDataJSON()).toEqual({
        schedule: { durationDays: 14, breakDays: 3 },
      });
      writes++;
      if (!schedule) cycle.revision = next(cycle.revision);
      schedule = { durationDays: 14, breakDays: 3 };
    }
    return route.fulfill({ json: { data: { schedule } }, headers: headers() });
  });
  await page.goto(board);
  await openDisplay(page);
  await button(page, "Project Fields").click();
  await choice(page, "Field").selectOption(cycle.id);
  await button(page, "Iterations").click();
  await label(page, "First Date").fill(saved.firstDate);
  await label(page, "Duration (Days)").fill("7");
  await label(page, "Break (Days)").fill("2");
  await button(page, "Add Iterations").click();
  await choice(page, "Iteration").selectOption(first.id);
  const duration = label(page, "Duration (Days)");
  await expect(duration).toHaveValue("7");
  await expect(duration).toHaveAttribute("min", "5");
  await expect(duration).toHaveAttribute("max", "9");
  await label(page, "Iteration Name").fill("Launch");
  await duration.fill("10");
  await button(page, "Save Iteration").click();
  expect(writes).toBe(1);
  await duration.fill("9");
  await button(page, "Save Iteration").click();
  await expect(choice(page, "Iteration").locator("option")).toHaveText([
    "New Iterations",
    "Launch · 2028-01-01 – 2028-01-09",
    "Iteration 2 · 2028-01-10 – 2028-01-16",
  ]);
  expect(writes).toBe(2);
  await page.clock.setFixedTime(new Date("2028-01-10T00:00:00Z"));
  await choice(page, "Iteration").selectOption(first.id);
  await expect(duration).toBeDisabled();
  await expect(label(page, "Iteration Name")).toBeEnabled();
  await button(page, "Schedule").click();
  await label(page, "Automatic Iterations").check();
  await label(page, "Break (Days)").fill("3");
  for (const count of [3, 4]) {
    await button(page, "Save Schedule").click();
    await expect.poll(() => writes).toBe(count);
    await expect(label(page, "Break (Days)")).toHaveValue("3");
    await expect(button(page, "Save Schedule")).toBeEnabled();
  }
  await expect(page.getByRole("alert")).toHaveCount(0);
});

test("an archived project keeps open field controls locked and dismissible", async ({ page }) => {
  const { server, rows } = await fixture(page);
  let writes = 0;
  await page.route(`${fields}/${rows[0].id}`, (route) => {
    writes++;
    return route.fulfill({ status: 422 });
  });
  await page.goto(board);
  await openDisplay(page);
  await button(page, "Project Fields").click();
  await choice(page, "Field").selectOption(rows[0].id);
  await label(page, "Field Name").fill("Other name");
  server.archived = true;
  await page
    .locator('main button[aria-label="Refresh"]')
    .evaluate((element: HTMLButtonElement) => element.click());
  await expect(button(page, "Save Field")).toBeDisabled();
  await expect(button(page, "Delete Field")).toBeDisabled();
  await expect(button(page, "Convert to Single Select")).toBeDisabled();
  await page
    .locator(".field-editor form")
    .evaluate((form: HTMLFormElement) => form.requestSubmit());
  expect(writes).toBe(0);
  await button(page, "Close Project Fields").click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(button(page, "Project Fields")).toHaveCount(0);
});

test("denial clears both task editors and their drafts", async ({ page }) => {
  const state = await fixture(page);
  await open(page);
  await choice(page, "Field").selectOption(state.rows[0].id);
  await label(page, "Value").fill("Private");
  state.reject = 403;
  await button(page, "Save Value").click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  expect(state.writes).toHaveLength(1);
});

test("switching fields discards the previous draft and rejects a value with a different task ETag", async ({
  page,
}) => {
  const { rows, writes } = await fixture(page);
  await open(page);
  await choice(page, "Field").selectOption(rows[0].id);
  await label(page, "Value").fill("Do not reuse");
  await choice(page, "Field").selectOption(rows[1].id);
  await expect(page.getByRole("spinbutton", { name: "Value" })).toHaveValue("");
  await page.route(`${root}/fields/${rows[0].id}`, (route) =>
    route.fulfill({
      headers: { ETag: tag("13") },
      json: { data: { type: "text", value: "Wrong snapshot" } },
    })
  );
  await choice(page, "Field").selectOption(rows[0].id);
  await expect(page.getByRole("alert")).toContainText("Refresh");
  await expect(button(page, "Save Value")).toHaveCount(0);
  expect(writes).toEqual([]);
});

test("requires a fresh live count and explicit keyboard confirmation before deleting", async ({
  page,
}) => {
  const { rows } = await fixture(page);
  const target = rows[1];
  const path = `${fields}/${target.id}`;
  const inspected: number[] = [];
  const deleted: number[] = [];
  let count = 2;
  await page.route(`${path}/impact`, (route) => {
    expect(route.request().method()).toBe("GET");
    inspected.push(count);
    return route.fulfill({
      headers: { ETag: tag(target.revision) },
      json: { data: { taskCount: count, conversionTasks: null } },
    });
  });
  await page.route(path, (route) => {
    checkWrite(route, "DELETE", target.revision);
    const { taskCount } = route.request().postDataJSON();
    deleted.push(taskCount);
    if (taskCount !== count) return route.fulfill({ status: 412 });
    rows.splice(rows.indexOf(target), 1);
    return route.fulfill({ status: 204 });
  });

  await page.goto(board);
  await openDisplay(page);
  await button(page, "Project Fields").press("Enter");
  const picker = choice(page, "Field");
  await picker.selectOption(target.id);
  expect(inspected).toEqual([]);
  await expect(button(page, "Convert to Single Select")).toHaveCount(0);
  const remove = button(page, "Delete Field");
  await remove.press("Enter");
  await expect(
    page.getByText("2 tasks have a value for “Distance”.", { exact: false })
  ).toBeVisible();
  const cancel = button(page, "Cancel");
  await expect(cancel).toBeFocused();
  await cancel.press("Enter");
  await expect(remove).toBeFocused();
  expect(deleted).toEqual([]);

  await remove.press("Enter");
  const confirm = button(page, "Confirm Deletion");
  await expect(confirm).toBeVisible();
  count = 0;
  await confirm.press("Enter");
  await expect(page.getByRole("alert")).toContainText("The field or task changed.");
  await expect(confirm).toHaveCount(0);
  await expect(remove).toBeDisabled();
  expect(deleted).toEqual([2]);

  await refreshFields(page).press("Enter");
  await expect(picker).toBeFocused();
  await expect(picker).toHaveValue(target.id);
  expect(inspected).toEqual([2, 2]);
  await remove.press("Enter");
  await expect(
    page.getByText("0 tasks have a value for “Distance”.", { exact: false })
  ).toBeVisible();
  await confirm.press("Enter");
  await expect(picker).toBeFocused();
  await expect(picker).toHaveValue("");
  await expect(picker.locator(`option[value="${target.id}"]`)).toHaveCount(0);
  expect(inspected).toEqual([2, 2, 0]);
  expect(deleted).toEqual([2, 0]);
});

test.describe("phone field conversion", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });
  test("converts captured values to choices and keeps the new type and options in the editor", async ({
    page,
  }) => {
    const { rows, values, server } = await fixture(page);
    const target = rows[0];
    const path = `${fields}/${target.id}`;
    const captured = { id: task.id, revision: task.revision };
    const retained = { ...stages[0], name: "Keep" };
    let converted = false;
    await page.route(`${path}/impact`, (route) =>
      route.fulfill({
        headers: { ETag: tag(target.revision) },
        json: { data: { taskCount: 1, conversionTasks: [captured] } },
      })
    );
    await page.route(`${path}/convert`, (route) => {
      checkWrite(route, "POST", target.revision);
      expect(converted).toBe(false);
      expect(route.request().postDataJSON()).toEqual({ type: "singleSelect", tasks: [captured] });
      converted = true;
      Object.assign(target, { type: "singleSelect", revision: next(target.revision) });
      server.task = { ...server.task, revision: next(server.task.revision) };
      values.set(target.id, { type: "singleSelect", value: retained.id });
      return route.fulfill({ headers: { ETag: tag(target.revision) }, json: { data: target } });
    });
    await page.route(`${path}/options`, (route) =>
      route.fulfill({
        headers: { ETag: tag(target.revision) },
        json: { data: { options: [retained] } },
      })
    );
    await page.goto(board);
    await openDisplay(page);
    await button(page, "Project Fields").tap();
    await choice(page, "Field").selectOption(target.id);
    const convert = button(page, "Convert to Single Select");
    expect((await convert.boundingBox())?.height).toBeGreaterThanOrEqual(44);
    await convert.tap();
    await expect(page.getByText("1 task has a value for “Notes”.", { exact: false })).toBeVisible();
    const confirm = button(page, "Confirm Conversion");
    expect((await confirm.boundingBox())?.height).toBeGreaterThanOrEqual(44);
    expect((await new AxeBuilder({ page }).include(".field-editor").analyze()).violations).toEqual(
      []
    );
    expect(converted).toBe(false);
    await confirm.tap();
    await expect(choice(page, "Field")).toBeFocused();
    await expect(choice(page, "Field Type")).toHaveValue("singleSelect");
    await expect(convert).toHaveCount(0);
    await button(page, "Options").tap();
    await expect(label(page, "Option Name")).toHaveValue(retained.name);
    await button(page, "Close Project Fields").tap();
    await button(page, task.title).tap();
    await button(page, "Custom Fields").tap();
    await choice(page, "Field").selectOption(target.id);
    await expect(choice(page, "Value")).toHaveValue(retained.id);
  });
});

test("rejects malformed and mixed impact snapshots before confirmation", async ({ page }) => {
  const { rows } = await fixture(page);
  const target = rows[0];
  const captured = { id: task.id, revision: task.revision };
  let snapshot: unknown;
  let revision = target.revision;
  await page.route(`${fields}/*/impact`, (route) =>
    route.fulfill({ headers: { ETag: tag(revision) }, json: { data: snapshot } })
  );
  const writes: string[] = [];
  await page.route(`${fields}/${target.id}/convert`, (route) => {
    writes.push(route.request().method());
    return route.fulfill({ status: 500 });
  });
  await page.goto(board);
  await openDisplay(page);
  await button(page, "Project Fields").click();
  const picker = choice(page, "Field");
  await picker.selectOption(target.id);
  for (const invalid of [
    { taskCount: 2, conversionTasks: [captured] },
    { taskCount: 2, conversionTasks: [captured, captured] },
    { taskCount: 1, conversionTasks: [{ ...captured, projectId: id(82) }] },
    { taskCount: 1, conversionTasks: [{ ...captured, revision: "0" }] },
  ]) {
    snapshot = invalid;
    await button(page, "Convert to Single Select").click();
    await expect(page.getByRole("alert")).toContainText("Couldn’t check the field values.");
    await expect(button(page, "Confirm Conversion")).toHaveCount(0);
    await refreshFields(page).click();
    await expect(picker).toBeFocused();
  }
  snapshot = { taskCount: 1, conversionTasks: [captured] };
  revision = next(target.revision);
  await button(page, "Convert to Single Select").click();
  await expect(page.getByRole("alert")).toContainText("Couldn’t check the field values.");
  await refreshFields(page).click();
  await expect(picker).toBeFocused();
  revision = rows[1].revision;
  await picker.selectOption(rows[1].id);
  await button(page, "Delete Field").click();
  await expect(page.getByRole("alert")).toContainText("Couldn’t check the field values.");
  await expect(button(page, "Confirm Deletion")).toHaveCount(0);
  expect(writes).toEqual([]);
});

test("discards an impact read after dismissal and a confirmation after going offline", async ({
  page,
}) => {
  const { rows } = await fixture(page);
  const target = rows[0];
  const path = `${fields}/${target.id}`;
  let release = () => {};
  const delayed = new Promise<void>((resolve) => {
    release = resolve;
  });
  let reads = 0;
  await page.route(`${path}/impact`, async (route) => {
    if (++reads === 1) await delayed;
    return route.fulfill({
      headers: { ETag: tag(target.revision) },
      json: { data: { taskCount: 0, conversionTasks: [] } },
    });
  });
  let writes = 0;
  await page.route(path, (route) => {
    writes++;
    return route.fulfill({ status: 500 });
  });
  await page.goto(board);
  await openDisplay(page);
  await button(page, "Project Fields").click();
  await choice(page, "Field").selectOption(target.id);
  await button(page, "Delete Field").click();
  await expect.poll(() => reads).toBe(1);
  await expect(page.getByText("Checking field values…")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("dialog")).toHaveCount(0);
  release();
  await openDisplay(page);
  await button(page, "Project Fields").click();
  await choice(page, "Field").selectOption(target.id);
  await expect(button(page, "Confirm Deletion")).toHaveCount(0);
  await button(page, "Delete Field").click();
  await expect(button(page, "Confirm Deletion")).toBeVisible();
  await page.evaluate(() => window.dispatchEvent(new Event("offline")));
  await expect(button(page, "Confirm Deletion")).toHaveCount(0);
  await expect(button(page, "Delete Field")).toBeDisabled();
  expect(reads).toBe(2);
  expect(writes).toBe(0);
});

test("refreshes after uncertain conversion without trusting a mixed-scope response", async ({
  page,
}) => {
  const { rows } = await fixture(page);
  const target = rows[0];
  const path = `${fields}/${target.id}`;
  let writes = 0;
  await page.route(`${path}/impact`, (route) =>
    route.fulfill({
      headers: { ETag: tag(target.revision) },
      json: { data: { taskCount: 0, conversionTasks: [] } },
    })
  );
  await page.route(`${path}/convert`, (route) => {
    writes++;
    Object.assign(target, { type: "singleSelect", revision: next(target.revision) });
    return route.fulfill({
      headers: { ETag: tag(target.revision) },
      json: { data: { ...target, projectId: id(82) } },
    });
  });
  await page.goto(board);
  await openDisplay(page);
  await button(page, "Project Fields").click();
  await choice(page, "Field").selectOption(target.id);
  await button(page, "Convert to Single Select").click();
  await button(page, "Confirm Conversion").click();
  await expect(page.getByRole("alert")).toContainText("Couldn’t confirm the change.");
  await expect(choice(page, "Field Type")).toHaveValue("text");
  await expect(button(page, "Confirm Conversion")).toHaveCount(0);
  await refreshFields(page).click();
  await expect(choice(page, "Field Type")).toHaveValue("singleSelect");
  expect(writes).toBe(1);
});

test("withholds unsupported conversion and closes the editor on denied impact", async ({
  page,
}) => {
  const { rows } = await fixture(page);
  const target = rows[0];
  let denied = false;
  await page.route(`${fields}/${target.id}/impact`, (route) =>
    denied
      ? route.fulfill({ status: 403 })
      : route.fulfill({
          headers: { ETag: tag(target.revision) },
          json: { data: { taskCount: 1, conversionTasks: null } },
        })
  );
  await page.goto(board);
  await openDisplay(page);
  await button(page, "Project Fields").click();
  await choice(page, "Field").selectOption(target.id);
  await button(page, "Convert to Single Select").click();
  await expect(
    page.getByRole("status").filter({ hasText: "too many stored values" })
  ).toBeVisible();
  await expect(button(page, "Confirm Conversion")).toHaveCount(0);
  await button(page, "Cancel").click();
  denied = true;
  await button(page, "Delete Field").click();
  await expect(page.getByRole("dialog", { name: "Project Fields" })).toHaveCount(0);
});

test("handles stale captured tasks and saved-view references without an implicit retry", async ({
  page,
}) => {
  const { rows } = await fixture(page);
  const target = rows[0];
  const path = `${fields}/${target.id}`;
  let captured = { id: task.id, revision: task.revision };
  const conversions: unknown[] = [];
  let reads = 0;
  let deletions = 0;
  await page.route(`${path}/impact`, (route) => {
    reads++;
    return route.fulfill({
      headers: { ETag: tag(target.revision) },
      json: { data: { taskCount: 1, conversionTasks: [captured] } },
    });
  });
  await page.route(`${path}/convert`, (route) => {
    checkWrite(route, "POST", target.revision);
    conversions.push(route.request().postDataJSON());
    return route.fulfill({ status: 412 });
  });
  await page.route(path, (route) => {
    deletions++;
    return route.fulfill({
      status: 422,
      json: { error: "This field is in use", code: "FIELD_IN_USE" },
    });
  });
  await page.goto(board);
  await openDisplay(page);
  await button(page, "Project Fields").click();
  await choice(page, "Field").selectOption(target.id);
  await button(page, "Convert to Single Select").click();
  await button(page, "Confirm Conversion").click();
  await expect(page.getByRole("alert")).toContainText("The field or task changed.");
  await expect(button(page, "Confirm Conversion")).toHaveCount(0);
  await refreshFields(page).click();
  await expect(choice(page, "Field")).toBeFocused();
  expect(reads).toBe(1);
  expect(conversions).toEqual([{ type: "singleSelect", tasks: [captured] }]);
  captured = { ...captured, revision: next(captured.revision) };
  await button(page, "Convert to Single Select").click();
  await button(page, "Confirm Conversion").click();
  await expect(page.getByRole("alert")).toContainText("The field or task changed.");
  expect(conversions[1]).toEqual({ type: "singleSelect", tasks: [captured] });
  await refreshFields(page).click();
  await button(page, "Delete Field").click();
  await button(page, "Confirm Deletion").click();
  await expect(page.getByRole("alert")).toContainText("This field is in use by a view.");
  expect(reads).toBe(3);
  expect(deletions).toBe(1);
});
