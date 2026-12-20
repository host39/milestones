import type { ProjectDto, SharedProjectDto, TaskCommentDto } from "@milestones/contracts";
import { expect, test } from "@playwright/test";
import {
  projectUrl as ownedProject,
  task as ownedTask,
  setup as setupTable,
} from "./fixtures/order";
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
  let grant: { id: string; readTasks: boolean; writeTasks: boolean } | undefined;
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
    const write = request.url().endsWith("/write");
    methods.push(write ? "PUT write" : tasks ? "PUT tasks" : request.method());
    grant =
      request.method() === "DELETE"
        ? undefined
        : { id: reader.id, readTasks: tasks || write, writeTasks: write };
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
  await dialog.getByRole("button", { name: "Grant Access" }).click();
  await expect(dialog.getByRole("alert")).toHaveText("Enter another account’s ID from Settings.");
  expect(methods).toEqual([]);

  await dialog.getByLabel("Reader Account ID").fill(reader.id.toUpperCase());
  const access = dialog.getByRole("combobox", { name: "Access" });
  await expect(access).toHaveValue("summary");
  await dialog.getByRole("button", { name: "Grant Access" }).click();
  await expect(dialog.getByText("Summary", { exact: true })).toBeVisible();
  await access.selectOption("tasks");
  await dialog.getByRole("button", { name: "Grant Access" }).click();
  await expect(dialog.getByText("Summary and tasks", { exact: true })).toBeVisible();
  await access.selectOption("write");
  await dialog.getByRole("button", { name: "Grant Access" }).click();
  await expect(dialog.getByText("Task status and priority editor")).toBeVisible();
  await dialog.getByRole("button", { name: `Revoke access for ${reader.id}` }).click();
  await expect(dialog.getByText("Access revoked.")).toBeVisible();
  await expect(dialog.getByText("No readers on this page.")).toBeVisible();
  expect(methods).toEqual(["PUT", "PUT tasks", "PUT write", "DELETE"]);
});

test("shared task writers review conflicts and lose the editor when access ends", async ({
  page,
}) => {
  const task = {
    id: "01994860-38b2-7123-8316-78234be122f1",
    title: "Shared handoff",
    status: "todo",
    priority: "medium",
    start: null,
    end: null,
  };
  const path = `/web/api/v1/shared-projects/${project.id}`;
  let write = false;
  let active = true;
  let revision = "12";
  const attempts: { etag?: string; body: { status?: string; priority?: string } }[] = [];
  await page.route("**/web/api/auth/me", (route) => route.fulfill({ json: { data: reader } }));
  await page.route(path, (route) => route.fulfill(active ? { json: { data: summary } } : missing));
  await page.route(`${path}/tasks?*`, (route) =>
    route.fulfill(
      active
        ? { ...list([task]), headers: { "X-Milestones-Shared-Write": write ? "1" : "0" } }
        : missing
    )
  );
  await page.route(`${path}/tasks/${task.id}`, (route) => {
    const request = route.request();
    expect(request.headers()["x-milestones-owner"]).toBe(reader.id);
    if (!active || !write) return route.fulfill(missing);
    if (request.method() === "PATCH") {
      expect(request.headers()["x-milestones-csrf"]).toBe("1");
      const body = request.postDataJSON();
      attempts.push({ etag: request.headers()["if-match"], body });
      if (request.headers()["if-match"] !== `"${revision}"`) {
        return route.fulfill({ status: 412, json: { error: "Stale", code: "STALE_REVISION" } });
      }
      task.status = body.status ?? task.status;
      task.priority = body.priority ?? task.priority;
      revision = "14";
    }
    return route.fulfill({ headers: { ETag: `"${revision}"` }, json: { data: task } });
  });
  await page.goto(sharedPath);
  const edit = page.getByRole("button", { name: `Edit ${task.title}` });
  await expect(page.getByText(task.title)).toBeVisible();
  await expect(edit).toHaveCount(0);
  write = true;
  await page.getByRole("button", { name: "Refresh Project" }).click();
  await edit.click();
  const editor = page.getByRole("dialog", { name: "Edit Shared Task" });
  const status = editor.getByRole("combobox", { name: "Status" });
  const save = editor.getByRole("button", { name: "Save Changes" });
  await expect(status).toHaveValue("todo");
  await expect(save).toBeDisabled();
  await status.selectOption("done");
  expect(attempts).toEqual([]);
  revision = "13";
  task.priority = "high";
  await save.click();
  await expect(editor.getByRole("alert")).toHaveText(
    "The task changed. Refresh to review your edits."
  );
  await editor.getByRole("button", { name: "Refresh", exact: true }).click();
  await expect(editor.getByRole("status")).toContainText(
    "Current values are Todo and High priority."
  );
  await expect(status).toHaveValue("done");
  await expect(editor.getByRole("combobox", { name: "Priority" })).toHaveValue("high");
  expect(attempts).toEqual([{ etag: '"12"', body: { status: "done" } }]);
  await save.click();
  await expect(editor).toHaveCount(0);
  expect(attempts).toEqual([
    { etag: '"12"', body: { status: "done" } },
    { etag: '"13"', body: { status: "done" } },
  ]);
  await edit.click();
  await expect(status).toHaveValue("done");
  await status.selectOption("todo");
  active = false;
  await save.click();
  await expect(editor).toHaveCount(0);
  await expect(page.getByRole("alert")).toHaveText("This shared project is unavailable.");
  expect(task.status).toBe("done");
});

const commentTime = "2026-03-25T12:00:00Z";
const commentId = "01994860-38b2-7123-8316-78234be122f9";

test("the owner posts plain comments from the normal task editor", async ({ page }) => {
  await setupTable(page, "table");
  const comments: TaskCommentDto[] = [];
  const text = '<img src="x" onerror="alert(1)">\nLeave this as text.';
  let posts = 0;
  await page.route(
    new RegExp(`${projectEndpoint}/tasks/${ownedTask.id}/comments(?:\\?.*)?$`),
    (route) => {
      const request = route.request();
      expect(request.headers()["x-milestones-owner"]).toBe(owner.id);
      if (request.method() === "GET") return route.fulfill(list(comments));
      expect(request.method()).toBe("POST");
      expect(request.headers()["x-milestones-csrf"]).toBe("1");
      expect(request.postDataJSON()).toEqual({ body: text });
      posts++;
      const entry = {
        id: commentId,
        authorId: owner.id,
        authorName: owner.displayName,
        body: text,
        createdAt: commentTime,
      };
      comments.unshift(entry);
      return route.fulfill({ status: 201, json: { data: entry } });
    }
  );
  await page.goto(`${ownedProject}/${viewIds.table}`);
  await page.getByRole("button", { name: ownedTask.title, exact: true }).click();
  const editor = page.getByRole("dialog", { name: "Task Details" });
  await editor.getByText("Comments", { exact: true }).click();
  const thread = editor.getByRole("region", { name: "Task comments" });
  await thread.getByRole("textbox", { name: "Comment" }).fill(text);
  expect(posts).toBe(0);
  await thread.getByRole("button", { name: "Post Comment" }).click();
  await expect(thread.getByText(text)).toBeVisible();
  await expect(thread.getByText("You", { exact: true })).toBeVisible();
  await expect(thread.locator("img")).toHaveCount(0);
  expect(posts).toBe(1);
});

test("shared readers can see comments, writers can post, and revocation clears the thread", async ({
  page,
}) => {
  const task = {
    id: "01994860-38b2-7123-8316-78234be122f2",
    title: "Shared handoff",
    status: "todo",
    priority: "medium",
    start: null,
    end: null,
  };
  const path = `/web/api/v1/shared-projects/${project.id}`;
  let active = true;
  let write = false;
  let posts = 0;
  const comments: TaskCommentDto[] = [
    {
      id: commentId,
      authorId: owner.id,
      authorName: owner.displayName,
      body: "Ready for review.",
      createdAt: commentTime,
    },
  ];
  await page.route("**/web/api/auth/me", (route) => route.fulfill({ json: { data: reader } }));
  await page.route(path, (route) => route.fulfill(active ? { json: { data: summary } } : missing));
  await page.route(`${path}/tasks?*`, (route) =>
    route.fulfill(
      active
        ? { ...list([task]), headers: { "X-Milestones-Shared-Write": write ? "1" : "0" } }
        : missing
    )
  );
  await page.route(new RegExp(`${path}/tasks/${task.id}/comments(?:\\?.*)?$`), (route) => {
    const request = route.request();
    expect(request.headers()["x-milestones-owner"]).toBe(reader.id);
    if (!active) return route.fulfill(missing);
    if (request.method() === "GET") return route.fulfill(list(comments));
    expect(write).toBe(true);
    expect(request.headers()["x-milestones-csrf"]).toBe("1");
    expect(request.postDataJSON()).toEqual({ body: "Reviewed." });
    posts++;
    const entry = {
      id: "01994860-38b2-7123-8316-78234be122fa",
      authorId: reader.id,
      authorName: reader.displayName,
      body: "Reviewed.",
      createdAt: commentTime,
    };
    comments.unshift(entry);
    return route.fulfill({ status: 201, json: { data: entry } });
  });
  await page.goto(sharedPath);
  const open = page.getByRole("button", { name: `Comments for ${task.title}` });
  await open.click();
  const dialog = page.getByRole("dialog", { name: `Comments for ${task.title}` });
  const thread = dialog.getByRole("region", { name: "Task comments" });
  await expect(thread.getByText("Ready for review.")).toBeVisible();
  await expect(thread.getByText(owner.displayName)).toBeVisible();
  await expect(thread.getByRole("button", { name: "Post Comment" })).toHaveCount(0);
  write = true;
  await dialog.getByRole("button", { name: `Close Comments for ${task.title}` }).click();
  await open.click();
  await thread.getByRole("textbox", { name: "Comment" }).fill("Reviewed.");
  await thread.getByRole("button", { name: "Post Comment" }).click();
  await expect(thread.getByText("Reviewed.")).toBeVisible();
  expect(posts).toBe(1);
  await expect(thread.getByRole("button", { name: "Refresh Comments" })).toBeEnabled();
  active = false;
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect(dialog.getByRole("alert")).toHaveText("Comments are unavailable.");
  await expect(dialog.getByText("Reviewed.")).toHaveCount(0);
  await expect(dialog.getByRole("button", { name: "Post Comment" })).toHaveCount(0);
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

test("owner assigns and clears a member in the current task editor", async ({ page }) => {
  await setupTable(page);
  const member = { id: reader.id, displayName: "Morgan Park" };
  let assignment: typeof member | null = null;
  const writes: string[] = [];
  const path = `/web/api/v1/projects/${ownedTask.projectId}/tasks/${ownedTask.id}/assignee`;
  await page.route(
    (url) => url.pathname === path,
    (route) => {
      const request = route.request();
      expect(request.headers()["x-milestones-owner"]).toBe(owner.id);
      if (request.method() === "GET") {
        return route.fulfill({
          json: { data: { assignee: assignment, candidates: { items: [member], total: 1 } } },
        });
      }
      expect(request.headers()["x-milestones-csrf"]).toBe("1");
      writes.push(request.method());
      if (request.method() === "PUT") {
        expect(request.postDataJSON()).toEqual({ assigneeId: member.id });
        assignment = member;
      } else {
        expect(request.method()).toBe("DELETE");
        assignment = null;
      }
      return route.fulfill({ status: 204 });
    }
  );
  await page.goto(`${ownedProject}/${viewIds.table}`);
  await page.getByRole("button", { name: ownedTask.title, exact: true }).click();
  const editor = page.getByRole("dialog", { name: "Task Details" });
  await editor.getByText("Assignee", { exact: true }).click();
  const panel = editor.getByRole("region", { name: "Task assignment" });
  await expect(panel.getByText("Unassigned", { exact: true })).toBeVisible();
  expect(writes).toEqual([]);
  await panel.getByRole("button", { name: "Assign to Morgan Park" }).press("Enter");
  await expect(panel.getByText("Assigned to Morgan Park", { exact: true })).toBeVisible();
  await panel.getByRole("button", { name: "Clear Assignee" }).click();
  await expect(panel.getByText("Unassigned", { exact: true })).toBeVisible();
  expect(writes).toEqual(["PUT", "DELETE"]);
});

test("shared task display requests assignee names and refreshes after revocation", async ({
  page,
}) => {
  const name = "<img src=x>";
  const task = {
    id: ownedTask.id,
    title: ownedTask.title,
    status: "todo",
    priority: "medium",
    start: null,
    end: null,
  };
  let assigned = true;
  const path = `/web/api/v1/shared-projects/${project.id}`;
  await page.route("**/web/api/auth/me", (route) => route.fulfill({ json: { data: reader } }));
  await page.route(path, (route) => route.fulfill({ json: { data: summary } }));
  await page.route(`${path}/tasks?*`, (route) => {
    expect(new URL(route.request().url()).searchParams.get("includeAssignees")).toBe("true");
    return route.fulfill(list([{ ...task, ...(assigned ? { assigneeName: name } : {}) }]));
  });
  await page.goto(sharedPath);
  const text = page.getByText(`Assigned to ${name}`, { exact: true });
  await expect(text).toBeVisible();
  await expect(page.getByRole("region", { name: "Shared tasks" }).locator("img")).toHaveCount(0);
  assigned = false;
  await page.getByRole("button", { name: "Refresh Project" }).click();
  await expect(text).toHaveCount(0);
});
