import AxeBuilder from "@axe-core/playwright";
import type { PatchViewRequest, ViewDto } from "@milestones/contracts";
import { expect, type Page } from "@playwright/test";
import { companion, initialRevision, projectUrl, setup, task, viewsPath } from "./fixtures/order";
import { openDisplay } from "./fixtures/screen";
import { test } from "./fixtures/test";
import { projectViews, viewIds } from "./fixtures/views";

const path = `${viewsPath}/${viewIds.board}`;
const url = `${projectUrl}/${viewIds.board}`;
const nextRevision = (revision: string) => String(BigInt(revision) + 1n);

async function setupSwimlanes(page: Page, capped = false) {
  const server = await setup(page);
  const writes: { input: PatchViewRequest; ifMatch: string }[] = [];
  let layout: ViewDto["layout"] = "board";
  function views() {
    return projectViews(task.projectId).map((view) =>
      view.id === viewIds.board
        ? { ...view, layout, boardSwimlane: server.boardSwimlane, revision: server.revision }
        : view
    );
  }
  await page.route(`${viewsPath}?*`, (route) =>
    route.fulfill({ json: { items: views(), total: 3 } })
  );
  await page.route(`${viewsPath.replace(/\/views$/, "/fields")}?*`, (route) =>
    route.fulfill({ json: { items: [], total: 0 } })
  );
  await page.route(path, (route) => {
    const request = route.request();
    expect(request.method()).toBe("PATCH");
    expect(request.headers()["x-milestones-csrf"]).toBeUndefined();
    const input: PatchViewRequest = request.postDataJSON();
    const ifMatch = request.headers()["if-match"];
    writes.push({ input, ifMatch });
    if (ifMatch !== `"${server.revision}"`) return route.fulfill({ status: 412 });
    layout = input.layout ?? layout;
    if (layout !== "board" && input.boardSwimlane === "priority")
      return route.fulfill({ status: 422 });
    server.boardSwimlane =
      layout === "board" ? (input.boardSwimlane ?? server.boardSwimlane) : "none";
    server.revision = nextRevision(server.revision);
    return route.fulfill({
      json: { data: views().find(({ id }) => id === viewIds.board) },
      headers: { ETag: `"${server.revision}"` },
    });
  });
  const limits = capped
    ? [{ lane: { kind: "status", status: "todo" }, maxItems: 0, count: 1, warning: true }]
    : [];
  await page.route(`${path}/wip-limits`, (route) =>
    route.fulfill({
      headers: { ETag: `"${server.revision}"` },
      json: { items: limits, total: limits.length },
    })
  );
  return { server, writes };
}

const matrix = (page: Page) => page.getByRole("table", { name: "Board by Priority" });
const row = (page: Page, priority: string) =>
  matrix(page)
    .getByRole("row")
    .filter({ has: page.getByRole("rowheader", { name: priority }) });

async function editView(page: Page) {
  await openDisplay(page);
  await page.getByRole("button", { name: "Edit View" }).click();
  return page.getByRole("dialog", { name: "Edit View" });
}

test("saves Priority grouping and resets it when a saved Board changes layout", async ({
  page,
}) => {
  test.setTimeout(60_000);
  const { server, writes } = await setupSwimlanes(page);
  await page.goto(url);
  await expect(page.getByRole("button", { name: `Move ${task.title}` })).toBeVisible();
  const edit = await editView(page);
  const grouping = edit.getByLabel("Swimlanes");
  await expect(grouping).toHaveValue("none");
  await grouping.selectOption({ label: "Priority" });
  await edit.getByRole("button", { name: "Save Changes" }).click();
  await expect(matrix(page)).toBeVisible();
  await page.reload();
  await expect(matrix(page).getByRole("rowheader")).toHaveText(["Urgent", "High", "Medium", "Low"]);
  await expect(matrix(page).getByRole("columnheader")).toHaveCount(4);
  expect((await new AxeBuilder({ page }).include(".swimlane-board").analyze()).violations).toEqual(
    []
  );
  const medium = row(page, "Medium").getByRole("cell");
  await expect(medium.nth(0).getByRole("button", { name: task.title, exact: true })).toBeVisible();
  await expect(
    medium.nth(1).getByRole("button", { name: companion.title, exact: true })
  ).toBeVisible();
  await expect(page.getByRole("button", { name: /^Move / })).toHaveCount(0);
  await medium.nth(0).getByRole("button", { name: task.title, exact: true }).press("ArrowRight");
  await medium.nth(0).getByRole("button", { name: task.title, exact: true }).dragTo(medium.nth(1));
  expect(server.writes).toEqual([]);
  expect(server.statusWrites).toEqual([]);

  await editView(page);
  await expect(grouping).toHaveValue("priority");
  await edit.getByLabel("Layout").selectOption("table");
  await expect(grouping).toHaveCount(0);
  await edit.getByRole("button", { name: "Save Changes" }).click();
  await expect(page.locator(".project-table")).toBeVisible();
  await page.reload();
  await expect(matrix(page)).toHaveCount(0);
  await expect(page.locator(".project-table")).toBeVisible();
  expect(server.boardSwimlane).toBe("none");
  expect(writes).toEqual([
    { input: { boardSwimlane: "priority" }, ifMatch: `"${initialRevision}"` },
    { input: { layout: "table" }, ifMatch: `"${nextRevision(initialRevision)}"` },
  ]);
});

test("edits task priority inside a saved matrix and keeps archived cards read-only", async ({
  page,
}) => {
  const { server } = await setupSwimlanes(page, true);
  server.boardSwimlane = "priority";
  await page.goto(url);
  await expect(
    matrix(page).getByRole("columnheader", { name: "Todo", exact: true }).getByText("1 / 0")
  ).toBeVisible();
  await expect(matrix(page).getByRole("button", { name: "Edit Limit for Todo" })).toHaveCount(1);
  await expect(matrix(page).getByText("Over the work-in-progress limit of 0.")).toHaveCount(1);
  const medium = row(page, "Medium");
  const urgent = row(page, "Urgent");
  await medium.getByRole("button", { name: task.title, exact: true }).click();
  const details = page.getByRole("dialog", { name: "Task Details" });
  await details.getByLabel("Priority").selectOption("urgent");
  await details.getByRole("button", { name: "Save Changes" }).click();
  await expect(urgent.getByRole("button", { name: task.title, exact: true })).toBeVisible();
  await expect(medium.getByRole("button", { name: task.title, exact: true })).toHaveCount(0);
  expect(server.statusWrites).toEqual([{ input: { priority: "urgent" }, ifMatch: '"12"' }]);
  expect(server.writes).toEqual([]);

  server.archived = true;
  await page.reload();
  await expect(urgent.getByText(task.title)).toBeVisible();
  await expect(urgent.getByRole("button", { name: task.title, exact: true })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Edit View" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: /^Edit Limit/ })).toHaveCount(0);
});

test("preserves a stale Priority setting for review and can explicitly clear it", async ({
  page,
}) => {
  const { server, writes } = await setupSwimlanes(page);
  await page.goto(url);
  const edit = await editView(page);
  const grouping = edit.getByLabel("Swimlanes");
  await grouping.selectOption("priority");
  server.revision = nextRevision(server.revision);
  await edit.getByRole("button", { name: "Save Changes" }).click();
  await expect(edit.getByRole("alert")).toContainText("The view changed");
  await expect(grouping).toBeDisabled();
  await edit.getByRole("button", { name: "Refresh" }).click();
  await expect(grouping).toHaveValue("priority");
  await expect(edit.getByRole("status")).toContainText("Review your changes");
  expect(writes).toHaveLength(1);
  await edit.getByRole("button", { name: "Save Changes" }).click();
  await expect(matrix(page)).toBeVisible();
  await editView(page);
  await grouping.selectOption("none");
  await edit.getByRole("button", { name: "Save Changes" }).click();
  await expect(page.getByRole("button", { name: `Move ${task.title}` })).toBeVisible();
  expect(writes[1].ifMatch).toBe(`"${nextRevision(initialRevision)}"`);
  expect(writes[2].input).toEqual({ boardSwimlane: "none" });
});
