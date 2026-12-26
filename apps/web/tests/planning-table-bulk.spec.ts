import AxeBuilder from "@axe-core/playwright";
import type { PatchTasksRequest, TaskDto } from "@milestones/contracts";
import { expect, type Page } from "@playwright/test";
import {
  companion,
  finished,
  initialRevision,
  projectUrl,
  setup,
  task,
  viewsPath,
} from "./fixtures/order";
import { test } from "./fixtures/test";
import { viewIds } from "./fixtures/views";

const tableUrl = `${projectUrl}/${viewIds.table}`;
const bulkPath = `/web/api/v1/projects/${task.projectId}/tasks`;
const tablePath = `${viewsPath}/${viewIds.table}/tasks`;
const filter = "status:done";
const button = (page: Page, name: string) => page.getByRole("button", { name, exact: true });
const check = (page: Page, title: string) =>
  page.getByRole("checkbox", { name: `Select ${title}`, exact: true });
const row = (page: Page, id: string) => page.locator(`[data-task-row="${id}"]`);
const changes = (page: Page) => page.getByRole("form", { name: "Bulk Edit Tasks" });

async function fixture(
  page: Page,
  rows: TaskDto[] = [{ ...task, revision: initialRevision }, companion, finished]
) {
  const order = await setup(page, "table");
  const server = {
    rows,
    writes: [] as PatchTasksRequest[],
    rejection: undefined as number | "malformed" | "foreign" | undefined,
    beforeWrite: Promise.resolve(),
    failRead: false,
  };
  await page.route(`${tablePath}?*`, (route) => {
    if (server.failRead) return route.fulfill({ status: 503 });
    const query = new URL(route.request().url()).searchParams;
    const offset = Number(query.get("offset"));
    const limit = Number(query.get("limit"));
    const items = server.rows.filter(
      (row) => query.get("filter") !== filter || row.status === "done"
    );
    return route.fulfill({
      headers: { "X-View-Revision": order.revision },
      json: { items: items.slice(offset, offset + limit), total: items.length },
    });
  });
  await page.route(bulkPath, async (route) => {
    const request = route.request();
    expect(request.method()).toBe("PATCH");
    expect(request.headers()["x-milestones-csrf"]).toBeUndefined();
    const input: PatchTasksRequest = request.postDataJSON();
    server.writes.push(input);
    await server.beforeWrite;
    if (typeof server.rejection === "number") return route.fulfill({ status: server.rejection });
    const revisions = new Map(input.items.map(({ id, revision }) => [id, revision]));
    if (
      input.items.some(
        ({ id, revision }) => !server.rows.some((row) => row.id === id && row.revision === revision)
      )
    )
      return route.fulfill({ status: 412 });
    server.rows = server.rows.map((row) => {
      if (!revisions.has(row.id)) return row;
      const status = input.status ?? row.status;
      const priority = input.priority ?? row.priority;
      return row.status === status && row.priority === priority
        ? row
        : { ...row, status, priority, revision: String(BigInt(row.revision) + 1n) };
    });
    const items = server.rows
      .filter(({ id }) => revisions.has(id))
      .sort((a, b) => a.id.localeCompare(b.id));
    if (server.rejection === "malformed")
      return route.fulfill({ json: { items, total: items.length + 1 } });
    if (server.rejection === "foreign")
      return route.fulfill({
        json: {
          items: items.map((row, index) =>
            index === 0 ? { ...row, projectId: companion.id, title: "Other project task" } : row
          ),
          total: items.length,
        },
      });
    return route.fulfill({ json: { items, total: items.length } });
  });
  return { order, server };
}

test("keyboard bulk edit uses selected revisions and refreshes canonical rows", async ({
  page,
}) => {
  test.setTimeout(60_000);
  const { server } = await fixture(page);
  await page.goto(tableUrl);
  const select = button(page, "Select Tasks");
  await expect(changes(page)).toHaveCount(0);
  await select.press("Enter");
  await page.keyboard.press("Tab");
  await expect(check(page, task.title)).toBeFocused();
  await check(page, finished.title).press("Space");
  await check(page, task.title).press("Space");
  await expect(changes(page).getByRole("status")).toHaveText("2 Selected");
  const apply = button(page, "Apply Changes");
  await expect(apply).toBeDisabled();
  await changes(page).getByLabel("Status").press("End");
  await changes(page).getByLabel("Priority").press("m");
  await expect(changes(page).getByLabel("Status")).toHaveValue("done");
  await expect(changes(page).getByLabel("Priority")).toHaveValue("medium");
  const audit = await new AxeBuilder({ page })
    .include(".table-tools")
    .include(".project-table")
    .analyze();
  expect(audit.violations).toEqual([]);

  const release = Promise.withResolvers<void>();
  server.beforeWrite = release.promise;
  try {
    await apply.press("Enter");
    await expect(button(page, "Saving…")).toBeDisabled();
    await expect(check(page, finished.title)).toBeDisabled();
    await expect(row(page, task.id).getByText("Todo", { exact: true })).toBeVisible();
  } finally {
    release.resolve();
  }
  await expect(changes(page)).toHaveCount(0);
  await expect(select).toBeFocused();
  await expect(row(page, task.id).getByText("Done", { exact: true })).toBeVisible();
  expect(server.writes).toEqual([
    {
      items: [
        { id: finished.id, revision: finished.revision },
        { id: task.id, revision: initialRevision },
      ],
      status: "done",
      priority: "medium",
    },
  ]);
  expect(server.rows.find(({ id }) => id === finished.id)?.revision).toBe(finished.revision);
  expect(server.rows.find(({ id }) => id === task.id)?.revision).toBe("9007199254740994");
});

test("a stale write requires refresh and a new selection", async ({ page }) => {
  const { server } = await fixture(page);
  await page.goto(tableUrl);
  await button(page, "Select Tasks").click();
  await check(page, task.title).check();
  await check(page, companion.title).check();
  const priority = changes(page).getByLabel("Priority");
  await priority.selectOption("urgent");
  server.rows[0] = { ...server.rows[0], title: "Updated train", revision: "9007199254740994" };
  await button(page, "Apply Changes").click();
  const issue = page.getByRole("alert").filter({ hasText: "The selected tasks changed" });
  await expect(issue).toBeVisible();
  await expect(button(page, "Apply Changes")).toBeDisabled();
  await issue.getByRole("button", { name: "Refresh Table" }).click();
  await expect(changes(page)).toHaveCount(0);
  expect(server.writes).toEqual([
    {
      items: [
        { id: task.id, revision: initialRevision },
        { id: companion.id, revision: companion.revision },
      ],
      priority: "urgent",
    },
  ]);
  await button(page, "Select Tasks").click();
  await check(page, "Updated train").check();
  await priority.selectOption("urgent");
  await button(page, "Apply Changes").click();
  await expect(changes(page)).toHaveCount(0);
  expect(server.writes.at(-1)).toEqual({
    items: [{ id: task.id, revision: "9007199254740994" }],
    priority: "urgent",
  });
});

for (const rejection of ["malformed", "foreign"] as const) {
  test(`a ${rejection} response preserves the table until explicit refresh`, async ({ page }) => {
    const { server } = await fixture(page);
    await page.goto(tableUrl);
    await button(page, "Select Tasks").click();
    await check(page, task.title).check();
    await changes(page).getByLabel("Priority").selectOption("high");
    server.rejection = rejection;
    await button(page, "Apply Changes").click();
    const issue = page.getByRole("alert").filter({ hasText: "Couldn’t confirm the update" });
    await expect(issue).toBeVisible();
    await expect(button(page, "Apply Changes")).toBeDisabled();
    await expect(row(page, task.id).getByText("medium")).toBeVisible();
    await expect(page.getByText("Other project task")).toHaveCount(0);
    await issue.getByRole("button", { name: "Refresh Table" }).click();
    await expect(changes(page)).toHaveCount(0);
    await expect(row(page, task.id).getByText("high")).toBeVisible();
    expect(server.writes).toHaveLength(1);
  });
}

test("authoritative denial clears the table and selected rows", async ({ page }) => {
  const { server } = await fixture(page);
  await page.goto(tableUrl);
  await button(page, "Select Tasks").click();
  await check(page, task.title).check();
  await changes(page).getByLabel("Priority").selectOption("high");
  server.rejection = 403;
  await button(page, "Apply Changes").click();
  await expect(page.getByRole("alert")).toContainText("Couldn’t load your workspace.");
  await expect(changes(page)).toHaveCount(0);
  await expect(row(page, task.id)).toHaveCount(0);
  expect(server.writes).toHaveLength(1);
});

test("a committed write stays locked if the canonical refresh fails", async ({ page }) => {
  const { server } = await fixture(page);
  await page.goto(tableUrl);
  await button(page, "Select Tasks").click();
  await check(page, task.title).check();
  await changes(page).getByLabel("Priority").selectOption("low");
  server.failRead = true;
  await button(page, "Apply Changes").click();
  const issue = page.getByRole("alert").filter({ hasText: "Couldn’t confirm the update" });
  await expect(issue).toBeVisible();
  const retry = issue.getByRole("button", { name: "Refresh Table" });
  await retry.click();
  await expect(retry).toBeEnabled();
  await expect(button(page, "Apply Changes")).toBeDisabled();
  server.failRead = false;
  await retry.click();
  await expect(issue).toHaveCount(0);
  await expect(changes(page)).toHaveCount(0);
  await expect(row(page, task.id).getByText("low")).toBeVisible();
  expect(server.writes).toHaveLength(1);
});

test("selection is bounded and clears when the filter scope changes", async ({ page }) => {
  test.setTimeout(60_000);
  const rows: TaskDto[] = Array.from({ length: 51 }, (_, index) => ({
    ...finished,
    id: `01994860-38b2-7123-8316-${String(index).padStart(12, "0")}`,
    title: `Task ${index + 1}`,
  }));
  const { server } = await fixture(page, rows);
  await page.goto(tableUrl);
  await button(page, "Select Tasks").click();
  const boxes = page.locator(".project-table [type='checkbox']");
  await expect(boxes).toHaveCount(51);
  for (let index = 0; index < 50; index++) await boxes.nth(index).press("Space");
  await expect(changes(page).getByRole("status")).toHaveText("50 Selected (Maximum 50)");
  await expect(boxes.last()).toBeDisabled();
  await boxes.first().press("Space");
  await boxes.last().press("Space");
  await expect(boxes.last()).toBeChecked();
  await expect(boxes.first()).toBeDisabled();

  await page.getByRole("combobox", { name: "Filter tasks" }).fill(filter);
  await page.getByRole("combobox", { name: "Filter tasks" }).press("Enter");
  await expect(button(page, "Select Tasks")).toBeEnabled();
  await expect(changes(page)).toHaveCount(0);
  await button(page, "Select Tasks").click();
  await expect(boxes.last()).not.toBeChecked();
  expect(server.writes).toEqual([]);
});

test("refresh invalidates changed selections before sending a write", async ({ page }) => {
  const { server } = await fixture(page);
  await page.goto(tableUrl);
  await button(page, "Select Tasks").click();
  await check(page, task.title).check();
  await changes(page).getByLabel("Status").selectOption("done");
  server.rows[0] = { ...server.rows[0], revision: "9007199254740994" };
  await button(page, "Refresh").click();
  await expect(
    page.getByRole("alert").filter({ hasText: "The selected tasks changed" })
  ).toBeVisible();
  await expect(button(page, "Apply Changes")).toBeDisabled();
  expect(server.writes).toEqual([]);
});

test.describe("phone bulk edit", () => {
  test.use({ isMobile: true, hasTouch: true, viewport: { width: 390, height: 844 } });
  test("touch selects rows and offline and archived tables block writes", async ({ page }) => {
    const { order, server } = await fixture(page);
    await page.goto(tableUrl);
    await button(page, "Select Tasks").tap();
    const checkbox = check(page, task.title);
    await expect(checkbox.locator("..")).toHaveCSS("width", "44px");
    await checkbox.locator("..").tap();
    await expect(checkbox).toBeChecked();
    await changes(page).getByLabel("Status").selectOption("done");
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(390);
    await button(page, "Apply Changes").tap();
    await expect(changes(page)).toHaveCount(0);
    await expect(row(page, task.id).getByText("Done", { exact: true })).toBeVisible();
    await button(page, "Select Tasks").tap();
    await check(page, companion.title).locator("..").tap();
    await changes(page).getByLabel("Priority").selectOption("high");
    await page.evaluate(() => window.dispatchEvent(new Event("offline")));
    await expect(check(page, companion.title)).toBeDisabled();
    await expect(button(page, "Apply Changes")).toBeDisabled();
    await changes(page).evaluate((form: HTMLFormElement) => form.requestSubmit());
    expect(server.writes).toEqual([
      { items: [{ id: task.id, revision: initialRevision }], status: "done" },
    ]);

    order.archived = true;
    await page.reload();
    await expect(page.getByText("Archived", { exact: true })).toBeVisible();
    await expect(button(page, "Select Tasks")).toHaveCount(0);
    await expect(check(page, task.title)).toHaveCount(0);
  });
});
