import type { ProjectDto, SharedProjectDto } from "@milestones/contracts";
import { expect, test } from "@playwright/test";
import { projectViews, viewIds } from "./fixtures/views";

const date = "2026-03-25T00:00:00Z";
const owner = {
  id: "01994860-38b2-7123-8316-78234be12230",
  username: "casey",
  displayName: "Casey Chen",
  role: "administrator",
  pending: false,
  disabled: false,
  createdAt: date,
  updatedAt: date,
};
const reader = { ...owner, id: "01994860-38b2-7123-8316-78234be12231" };
const summary: SharedProjectDto = {
  id: "01994860-38b2-7123-8316-78234be12232",
  title: "Release Handoff",
  description: "The release is ready for review.",
  status: "inProgress",
  start: "2026-03-25",
  end: "2026-03-30",
};
const project: ProjectDto = {
  ...summary,
  goalId: null,
  archived: false,
  icon: "",
  color: null,
  readme: "Private project notes",
  revision: "1",
  createdAt: date,
  updatedAt: date,
};
const projectEndpoint = `/web/api/v1/projects/${project.id}`;
const sharedPath = `/#/shared-projects/${project.id}`;
const list = (items: object[], total = items.length) => ({ json: { items, total } });
const missing = { status: 404, json: { error: "Unavailable", code: "ENTITY_NOT_FOUND" } };

test("manages summary and task invitations from the project's verified account", async ({
  page,
  baseURL,
}) => {
  await page.context().grantPermissions(["clipboard-read", "clipboard-write"]);
  const methods: string[] = [];
  let grant: { id: string; readTasks: boolean } | undefined;
  await page.route("**/web/api/auth/me", (route) => route.fulfill({ json: { data: owner } }));
  await page.route("**/web/api/v1/goals?*", (route) => route.fulfill(list([])));
  await page.route("**/web/api/v1/projects?*", (route) =>
    route.fulfill(list(route.request().url().includes("archived=true") ? [] : [project]))
  );
  await page.route("**/web/api/v1/changes/stream", (route) =>
    route.fulfill({ contentType: "text/event-stream", body: "retry: 60000\n\n" })
  );
  await page.route(projectEndpoint, (route) =>
    route.fulfill({ headers: { ETag: '"1"' }, json: { data: project } })
  );
  await page.route(`${projectEndpoint}/views?*`, (route) =>
    route.fulfill(list(projectViews(project.id)))
  );
  await page.route(`${projectEndpoint}/views/*/tasks?*`, (route) =>
    route.fulfill({ ...list([]), headers: { "X-View-Revision": "1" } })
  );
  await page.route(`${projectEndpoint}/readers?*`, (route) => {
    expect(route.request().headers()["x-milestones-owner"]).toBe(owner.id);
    return route.fulfill(list(grant ? [grant] : []));
  });
  await page.route(`${projectEndpoint}/readers/${reader.id}**`, (route) => {
    const request = route.request();
    expect(request.headers()["x-milestones-owner"]).toBe(owner.id);
    expect(request.headers()["x-milestones-csrf"]).toBe("1");
    expect(request.headers().authorization).toBeUndefined();
    const tasks = request.url().endsWith("/tasks");
    methods.push(tasks ? "PUT tasks" : request.method());
    grant = request.method() === "DELETE" ? undefined : { id: reader.id, readTasks: tasks };
    return route.fulfill({ status: 204 });
  });

  await page.goto(`/#/projects/${project.id}/views/${viewIds.table}`);
  await page.getByRole("button", { name: `${owner.displayName} menu` }).click();
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Settings" });
  await expect(settings.getByText(owner.id, { exact: true })).toBeVisible();
  await settings.getByRole("button", { name: "Close Settings" }).click();
  await page.getByRole("button", { name: "Share", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Share Project" });
  const shareLink = new URL(sharedPath, baseURL).href;
  await expect(dialog.getByLabel("Project Link")).toHaveValue(shareLink);
  await dialog.getByRole("button", { name: "Copy Link" }).click();
  await expect(dialog.getByRole("status")).toHaveText("Link copied.");
  expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(shareLink);

  await dialog.getByLabel("Reader Account ID").fill(owner.id);
  await dialog.getByRole("button", { name: "Grant Read Access" }).click();
  await expect(dialog.getByRole("alert")).toHaveText("Enter another account’s ID from Settings.");
  expect(methods).toEqual([]);

  await dialog.getByLabel("Reader Account ID").fill(reader.id.toUpperCase());
  const include = dialog.getByRole("checkbox", {
    name: "Include task titles, status, priority, and dates",
  });
  await expect(include).not.toBeChecked();
  await dialog.getByRole("button", { name: "Grant Read Access" }).click();
  await expect(dialog.getByText("Summary", { exact: true })).toBeVisible();
  await include.check();
  await dialog.getByRole("button", { name: "Grant Read Access" }).click();
  await expect(dialog.getByText("Summary and tasks")).toBeVisible();
  await dialog.getByRole("button", { name: `Revoke access for ${reader.id}` }).click();
  await expect(dialog.getByText("Access revoked.")).toBeVisible();
  await expect(dialog.getByText("No readers on this page.")).toBeVisible();
  expect(methods).toEqual(["PUT", "PUT tasks", "DELETE"]);
});

test("opens only the signed-in shared summary and clears it after access ends", async ({
  page,
}) => {
  let allowed = true;
  let taskAllowed = false;
  let account: typeof owner | undefined;
  const reads: string[] = [];
  await page.route("**/web/api/auth/me", (route) =>
    account ? route.fulfill({ json: { data: account } }) : route.fulfill({ status: 401 })
  );
  await page.route("**/web/api/auth/setup", (route) =>
    route.fulfill({
      json: {
        data: {
          needsSetup: false,
          registration: "off",
          methods: ["password"],
          passwordRecovery: false,
        },
      },
    })
  );
  await page.route(`**/web/api/v1/shared-projects/${project.id}`, (route) => {
    const id = route.request().headers()["x-milestones-owner"];
    reads.push(id);
    return route.fulfill(allowed && id === reader.id ? { json: { data: summary } } : missing);
  });
  await page.route(`**/web/api/v1/shared-projects/${project.id}/tasks?*`, (route) => {
    const id = route.request().headers()["x-milestones-owner"];
    if (!allowed || !taskAllowed || id !== reader.id) return route.fulfill(missing);
    const offset = Number(new URL(route.request().url()).searchParams.get("offset"));
    const items = offset
      ? [{ id: "01994860-38b2-7123-8316-78234be122f0", title: "Later task" }]
      : Array.from({ length: 20 }, (_, index) => ({
          id: `01994860-38b2-7123-8316-78234be122${index.toString(16).padStart(2, "0")}`,
          title: index ? `Handoff ${index}` : "Shared handoff",
        }));
    return route.fulfill(
      list(
        items.map((item) => ({
          ...item,
          status: "todo",
          priority: "high",
          start: null,
          end: "2026-03-30",
        })),
        21
      )
    );
  });
  const personal: string[] = [];
  page.on("request", (request) => {
    const path = new URL(request.url()).pathname;
    if (path.startsWith("/web/api/v1/") && !path.startsWith("/web/api/v1/shared-projects/")) {
      personal.push(path);
    }
  });
  await page.goto(sharedPath);
  await expect(page.getByRole("heading", { name: "Sign In" })).toBeVisible();
  expect(reads).toEqual([]);

  account = owner;
  await page.reload();
  await expect(page.getByRole("alert")).toHaveText("This shared project is unavailable.");
  await expect(page.getByRole("heading", { name: project.title })).toHaveCount(0);

  account = reader;
  await page.reload();
  await expect(page.getByRole("heading", { name: project.title })).toBeVisible();
  await expect(page.getByText(summary.description)).toBeVisible();
  await expect(page.getByText("In Progress")).toBeVisible();
  await expect(page.getByText("Private project notes")).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Share", exact: true })).toHaveCount(0);
  await expect(page.getByRole("region", { name: "Shared tasks" })).toHaveCount(0);
  taskAllowed = true;
  await page.getByRole("button", { name: "Refresh Project" }).click();
  await expect(page.getByText("Shared handoff")).toBeVisible();
  await expect(page.getByRole("link", { name: "Shared handoff" })).toHaveCount(0);
  await page.getByRole("button", { name: "Next" }).click();
  await expect(page.getByText("Later task")).toBeVisible();
  await page.context().setOffline(true);
  await expect(page.getByText("Reconnect to view this project.")).toBeVisible();
  await expect(page.getByRole("heading", { name: project.title })).toHaveCount(0);
  await expect(page.getByText("Later task")).toHaveCount(0);
  allowed = false;
  await page.context().setOffline(false);
  await expect(page.getByRole("alert")).toHaveText("This shared project is unavailable.");
  expect(personal).toEqual([]);
});

test("discovers granted summaries from Home and clears revoked projects on refresh", async ({
  page,
}) => {
  let allowed = true;
  let reads = 0;
  await page.route("**/web/api/auth/me", (route) => route.fulfill({ json: { data: reader } }));
  await page.route("**/web/api/v1/**?*", (route) => route.fulfill(list([])));
  await page.route("**/web/api/v1/changes/stream", (route) =>
    route.fulfill({ contentType: "text/event-stream", body: "retry: 60000\n\n" })
  );
  await page.route("**/web/api/v1/shared-projects?*", (route) => {
    expect(route.request().headers()["x-milestones-owner"]).toBe(reader.id);
    reads++;
    return route.fulfill(list(allowed ? [summary] : []));
  });
  await page.route(`**/web/api/v1/shared-projects/${project.id}`, (route) =>
    route.fulfill({ json: { data: summary } })
  );
  await page.route(`**/web/api/v1/shared-projects/${project.id}/tasks?*`, (route) =>
    route.fulfill(missing)
  );
  await page.goto("/#/");
  const disclosure = page.getByText("Shared With Me", { exact: true });
  await expect(disclosure).toBeVisible();
  expect(reads).toBe(0);
  await disclosure.click();
  const granted = page.getByRole("link", { name: summary.title });
  await expect(granted).toHaveAttribute("href", sharedPath.slice(1));
  allowed = false;
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect(granted).toHaveCount(0);
  await expect(page.getByText("No shared projects on this page.")).toBeVisible();
  allowed = true;
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await granted.click();
  await expect(page.getByRole("heading", { name: summary.title })).toBeVisible();
});
