import type { PatchViewRequest, ProjectDto, ViewDto } from "@milestones/contracts";
import { expect, type Page } from "@playwright/test";
import { openPlanning } from "./fixtures/order";
import { openDisplay } from "./fixtures/screen";
import { test } from "./fixtures/test";
import { projectViews, viewIds } from "./fixtures/views";

const date = "2026-03-25T00:00:00Z";
const project: ProjectDto = {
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
  revision: "12",
  createdAt: date,
  updatedAt: date,
};
const bare = `/#/projects/${project.id}`;
const path = `/web/api/v1/projects/${project.id}`;
const newViewId = "01994860-38b2-7123-8316-78234be12243";
const viewUrl = (viewId: string) => `${bare}/views/${viewId}`;
const list = (items: object[], total = items.length) => ({ json: { items, total } });

function updateView(view: ViewDto, patch: PatchViewRequest): ViewDto {
  const next = { ...view, ...patch, revision: String(BigInt(view.revision) + 1n) };
  if (next.layout !== "table") {
    next.tableColumnWidths = {};
    next.tableColumns = [];
  }
  return next;
}

async function setup(page: Page) {
  const server = {
    project: { ...project },
    views: projectViews(project.id),
    writes: [] as { method: string; revision: string; body: object | null }[],
    projectCreated: true,
    rejectWrites: false,
  };
  await page.route("**/web/api/auth/me", (route) =>
    route.fulfill({
      json: {
        data: {
          id: "01994860-38b2-7123-8316-78234be12230",
          username: "casey",
          displayName: "Casey Chen",
          role: "administrator",
          pending: false,
          disabled: false,
          createdAt: date,
          updatedAt: date,
        },
      },
    })
  );
  await page.route("**/web/api/v1/goals?*", (route) => route.fulfill(list([])));
  await page.route(/\/web\/api\/v1\/projects(?:\?.*)?$/, (route) => {
    const request = route.request();
    if (request.method() === "GET") {
      const archive = new URL(request.url()).searchParams.get("archived") === "true";
      return route.fulfill(
        list(server.projectCreated && archive === server.project.archived ? [server.project] : [])
      );
    }
    expect(request.postDataJSON()).toEqual({
      title: project.title,
      goalId: null,
      initialLayout: "board",
    });
    server.projectCreated = true;
    const order = [viewIds.board, viewIds.table, viewIds.roadmap];
    server.views = server.views
      .map((view) => ({ ...view, order: order.indexOf(view.id) }))
      .sort((a, b) => a.order - b.order);
    return route.fulfill({ status: 201, json: { data: server.project } });
  });
  await page.route(path, (route) =>
    route.fulfill({
      json: { data: server.project },
      headers: { ETag: `"${server.project.revision}"` },
    })
  );
  await page.route(new RegExp(`${path}/views/[^/]+/(?:roadmap-)?tasks\\?`), (route) => {
    const id = new URL(route.request().url()).pathname.split("/").at(-2);
    const view = server.views.find((item) => item.id === id);
    if (!view) return route.fulfill({ status: 404 });
    return route.fulfill({ ...list([]), headers: { "X-View-Revision": view.revision } });
  });
  await page.route(`${path}/views?*`, (route) => {
    const url = new URL(route.request().url());
    const offset = Number(url.searchParams.get("offset"));
    expect(url.searchParams.get("limit")).toBe("100");
    return route.fulfill(list(server.views.slice(offset, offset + 1), server.views.length));
  });
  await page.route(new RegExp(`${path}/views(?:/[^/?]+)?(?:\\?.*)?$`), (route) => {
    const request = route.request();
    const url = new URL(request.url());
    const method = request.method();
    if (method === "GET") return route.fallback();
    const headers = request.headers();
    expect(headers["x-milestones-csrf"]).toBeUndefined();
    const id = url.pathname.split("/").at(-1);
    const current = server.views.find((view) => view.id === id);
    const body = request.postDataJSON();
    server.writes.push({ method, revision: headers["if-match"], body });
    if (server.rejectWrites) return route.fulfill({ status: 403 });
    const revision = method === "POST" ? server.project.revision : current?.revision;
    if (headers["if-match"] !== `"${revision}"`) return route.fulfill({ status: 412 });
    if (method === "DELETE") {
      expect(headers["content-type"]).toBeUndefined();
      expect(body).toBeNull();
      server.views = server.views.filter((view) => view !== current);
      return route.fulfill({ status: 204 });
    }
    if (method === "POST") {
      const next: ViewDto = {
        ...server.views[0],
        ...body,
        id: newViewId,
        tableColumnWidths: {},
        tableColumns: [],
        revision: "1",
        order: server.views.length,
      };
      server.views.push(next);
      return route.fulfill({ status: 201, headers: { ETag: '"1"' }, json: { data: next } });
    }
    if (!current) return route.fulfill({ status: 404 });
    const next = updateView(current, body);
    server.views = server.views.map((view) => (view === current ? next : view));
    return route.fulfill({
      headers: { ETag: `"${next.revision}"` },
      json: { data: next },
    });
  });
  return server;
}

test("opens the initial project layout at its saved view URL", async ({ page }) => {
  const server = await setup(page);
  server.projectCreated = false;
  await page.goto("/");
  await page.getByRole("button", { name: "New", exact: true }).click();
  await page.getByRole("button", { name: "New Project" }).click();
  const dialog = page.getByRole("dialog", { name: "New Project" });
  await dialog.getByLabel("Project Name").fill(project.title);
  await dialog.getByLabel("Initial View").selectOption("board");
  await dialog.getByRole("button", { name: "Create Project" }).click();
  await expect(page).toHaveURL(new RegExp(`${viewUrl(viewIds.board)}$`));
  await expect(page.getByRole("link", { name: "Board" })).toHaveAttribute("aria-current", "page");
  await expect(page.getByRole("region", { name: "In Progress" })).toBeVisible();
  await openPlanning(page, () => page.reload());
  await expect(page.getByRole("link", { name: "Board" })).toHaveAttribute("aria-current", "page");
});

test("copies a saved view into a new tab and protects an unsaved draft", async ({ page }) => {
  test.setTimeout(60_000);
  const server = await setup(page);
  const source = server.views[0];
  source.filter = "is:open";
  source.tableGrouping = "priority";
  source.tableColumnWidths = { title: 430 };
  source.sort = [{ field: "priority", direction: "desc" }];
  await page.route(`${path}/views/${source.id}/duplicate`, (route) => {
    expect(route.request().method()).toBe("POST");
    expect(route.request().headers()["if-match"]).toBe(`"${source.revision}"`);
    expect(route.request().postData()).toBeNull();
    const copy: ViewDto = {
      ...source,
      id: newViewId,
      title: "Table Copy",
      order: 3,
    };
    server.views.push(copy);
    return route.fulfill({ status: 201, json: { data: copy }, headers: { ETag: '"1"' } });
  });
  await page.goto(viewUrl(source.id));
  await openDisplay(page);
  await page.getByRole("button", { name: "Edit View" }).click();
  const editor = page.getByRole("dialog", { name: "Edit View" });
  const duplicate = editor.getByRole("button", { name: "Duplicate View" });
  await editor.getByLabel("View Name").fill("Draft");
  await expect(duplicate).toBeDisabled();
  await editor.getByLabel("View Name").fill("Table");
  await duplicate.click();
  await expect(page).toHaveURL(new RegExp(`${viewUrl(newViewId)}$`));
  await expect(page.getByRole("link", { name: "Table Copy" })).toHaveAttribute(
    "aria-current",
    "page"
  );
  const taskHeading = page.locator(".dashboard-labels .table-column-heading").getByText("Task");
  await expect(taskHeading).toHaveCSS("width", "430px");
  await openDisplay(page);
  await page.getByRole("button", { name: "Resize Columns" }).click();
  await page.getByRole("slider", { name: "Resize Task column" }).press("ArrowRight");
  await page.getByRole("button", { name: "Save Widths" }).click();
  await expect(page.getByRole("button", { name: "Save Widths" })).toHaveCount(0);
  await openPlanning(page, () => page.reload());
  await expect(taskHeading).toHaveCSS("width", "446px");
  await page.getByRole("link", { name: "Table", exact: true }).click();
  await expect(taskHeading).toHaveCSS("width", "430px");
  await page.getByRole("link", { name: "Table Copy", exact: true }).click();
  await openDisplay(page);
  await page.getByRole("button", { name: "Edit View" }).click();
  await expect(editor.getByLabel("Default Task Filter")).toHaveValue("is:open");
  await expect(editor.getByLabel("Default Row Grouping")).toHaveValue("priority");
  await editor.getByLabel("View Name").fill("Renamed Copy");
  await editor.getByRole("button", { name: "Save Changes" }).click();
  await expect(editor).toBeHidden();
  await expect(taskHeading).toHaveCSS("width", "446px");

  await openDisplay(page);
  await page.getByRole("button", { name: "Edit View" }).click();
  await editor.getByLabel("Layout").selectOption("roadmap");
  await editor.getByRole("button", { name: "Save Changes" }).click();
  await expect(editor).toBeHidden();
  await expect(page.getByRole("button", { name: "Resize Columns" })).toHaveCount(0);
  expect(server.views.find(({ id }) => id === newViewId)?.tableColumnWidths).toEqual({});
  expect(server.writes.slice(-2).map(({ body }) => body)).toEqual([
    { title: "Renamed Copy" },
    { layout: "roadmap" },
  ]);
});

test("moves a saved view within its tabs and keeps it selected", async ({ page }) => {
  const server = await setup(page);
  const table = server.views[0];
  await page.route(`${path}/views/${table.id}/move/later`, (route) => {
    expect(route.request().method()).toBe("POST");
    expect(route.request().headers()["if-match"]).toBe('"12"');
    const [first, second, third] = server.views;
    server.views = [
      { ...second, order: 0, revision: "2" },
      { ...first, order: 1, revision: "2" },
      third,
    ];
    server.project.revision = "13";
    return route.fulfill({ status: 204 });
  });
  const tabs = page.getByRole("navigation", { name: "Views" }).getByRole("link");
  await page.goto(viewUrl(table.id));
  await openDisplay(page);
  await page.getByRole("button", { name: "Edit View" }).click();
  const editor = page.getByRole("dialog", { name: "Edit View" });
  await expect(editor.getByRole("button", { name: "Move Earlier" })).toBeDisabled();
  await editor.getByRole("button", { name: "Move Later" }).click();
  await expect(tabs).toHaveText(["Board", "Table", "Roadmap"]);
  await expect(page).toHaveURL(new RegExp(`${viewUrl(table.id)}$`));
  await expect(tabs.nth(1)).toHaveAttribute("aria-current", "page");
  await page.reload();
  await expect(tabs).toHaveText(["Board", "Table", "Roadmap"]);
});

test("creates, changes, discards and deletes saved views by ID", async ({ page }) => {
  test.setTimeout(60_000);
  const server = await setup(page);
  await Promise.all([
    page.waitForResponse(
      (response) => response.ok() && new URL(response.url()).pathname === `${path}/views`,
      { timeout: 15000 }
    ),
    page.goto(bare),
  ]);
  await expect(page).toHaveURL(new RegExp(`${viewUrl(viewIds.table)}$`));
  await page.getByRole("button", { name: "New View" }).click();
  const add = page.getByRole("dialog", { name: "New View" });
  await add.getByLabel("View Name").fill("Upcoming");
  await add.getByLabel("Layout").selectOption("roadmap");
  await add.getByRole("combobox", { name: "Sort By", exact: true }).selectOption("due");
  await add.getByRole("button", { name: "Create View" }).click();
  await expect(page).toHaveURL(new RegExp(`${viewUrl(newViewId)}$`));
  await expect(page.getByRole("group", { name: "Roadmap scale" })).toBeVisible();

  const edit = page.getByRole("dialog", { name: "Edit View" });
  await openDisplay(page);
  await page.getByRole("button", { name: "Edit View" }).click();
  await edit.getByLabel("View Name").fill("Unsaved");
  await edit.getByRole("combobox", { name: "Sort By", exact: true }).selectOption("");
  await expect(edit.getByRole("status")).toHaveText("Unsaved changes");
  await edit.getByRole("button", { name: "Discard" }).click();
  expect(server.writes).toHaveLength(1);
  await expect(page.getByRole("link", { name: "Upcoming" })).toHaveAttribute(
    "aria-current",
    "page"
  );

  await openDisplay(page);
  await page.getByRole("button", { name: "Edit View" }).click();
  await expect(edit.getByRole("combobox", { name: "Sort By", exact: true })).toHaveValue("due");
  await edit.getByLabel("View Name").fill("Confirmed");
  await edit.getByLabel("Layout").selectOption("board");
  await edit.getByRole("button", { name: "Save Changes" }).click();
  await expect(page.getByRole("link", { name: "Confirmed" })).toHaveAttribute(
    "aria-current",
    "page"
  );
  await openPlanning(page, () => page.reload());
  await expect(page.getByRole("region", { name: "In Progress" })).toBeVisible();

  await openDisplay(page);
  await page.getByRole("button", { name: "Edit View" }).click();
  await edit.getByRole("button", { name: "Delete View" }).click();
  await expect(edit.getByText("Delete “Confirmed” from this project?")).toBeVisible();
  await edit.getByRole("button", { name: "Cancel" }).click();
  expect(server.writes).toHaveLength(2);
  await edit.getByRole("button", { name: "Delete View" }).click();
  await edit.getByRole("button", { name: "Delete View" }).click();
  await expect(page).toHaveURL(new RegExp(`${viewUrl(viewIds.table)}$`));
  await expect(page.getByRole("link", { name: "Confirmed" })).toHaveCount(0);
  expect(server.writes).toEqual([
    {
      method: "POST",
      revision: '"12"',
      body: { title: "Upcoming", layout: "roadmap", sort: [{ field: "due", direction: "asc" }] },
    },
    { method: "PATCH", revision: '"1"', body: { title: "Confirmed", layout: "board" } },
    { method: "DELETE", revision: '"2"', body: null },
  ]);
});

test("requires review on stale views and removes editing controls for archives", async ({
  page,
}) => {
  test.setTimeout(60_000);
  const server = await setup(page);
  server.views = server.views.slice(0, 1);
  await page.goto(viewUrl(viewIds.table));
  await openDisplay(page);
  await page.getByRole("button", { name: "Edit View" }).click();
  const edit = page.getByRole("dialog", { name: "Edit View" });
  await expect(edit.getByRole("button", { name: "Delete View" })).toHaveCount(0);
  await edit.getByLabel("Layout").selectOption("board");
  await edit.getByRole("combobox", { name: "Sort By", exact: true }).selectOption("title");
  await edit.getByRole("combobox", { name: "Sort Direction", exact: true }).selectOption("desc");
  server.views[0] = {
    ...server.views[0],
    title: "New title on server",
    sort: [{ field: "status", direction: "asc" }],
    revision: "2",
  };
  await edit.getByRole("button", { name: "Save Changes" }).click();
  await expect(edit.getByRole("alert")).toContainText("The view changed");
  await edit.getByRole("button", { name: "Refresh" }).click();
  await expect(edit.getByLabel("View Name")).toHaveValue("New title on server");
  await expect(edit.getByLabel("Layout")).toHaveValue("board");
  await expect(edit.getByRole("combobox", { name: "Sort By", exact: true })).toHaveValue("title");
  await expect(edit.getByRole("combobox", { name: "Sort Direction", exact: true })).toHaveValue(
    "desc"
  );
  expect(server.writes).toHaveLength(1);
  await edit.getByRole("button", { name: "Save Changes" }).click();
  await expect(page.getByRole("link", { name: "New title on server" })).toHaveAttribute(
    "aria-current",
    "page"
  );
  expect(server.writes.map((write) => write.body)).toEqual([
    { layout: "board", sort: [{ field: "title", direction: "desc" }] },
    { layout: "board", sort: [{ field: "title", direction: "desc" }] },
  ]);

  server.project.archived = true;
  await openPlanning(page, () => page.reload());
  await expect(page.getByText("Archived", { exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: "New View" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Edit View" })).toHaveCount(0);
});

test("wipes a rejected view draft and private tabs before rechecking the account", async ({
  page,
}) => {
  const server = await setup(page);
  server.rejectWrites = true;
  await page.goto(viewUrl(viewIds.table));
  await openDisplay(page);
  await page.getByRole("button", { name: "Edit View" }).click();
  const edit = page.getByRole("dialog", { name: "Edit View" });
  await edit.getByLabel("View Name").fill("Private draft");
  const recheck = Promise.withResolvers<void>();
  await page.route("**/web/api/auth/me", async (route) => {
    await recheck.promise;
    await route.fulfill({ status: 401 });
  });
  await edit.getByRole("button", { name: "Save Changes" }).click();
  await expect(edit).toHaveCount(0);
  await expect(page.getByRole("navigation", { name: "Views" })).toHaveCount(0);
  recheck.resolve();
});
