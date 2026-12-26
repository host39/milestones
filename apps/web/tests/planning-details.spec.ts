import { readFile } from "node:fs/promises";
import type { GoalDto, McpActionDto, McpSettingsDto, ProjectDto } from "@milestones/contracts";
import { expect, type Page, type Request } from "@playwright/test";
import { project, projectUrl, setup, signedInOwner, task } from "./fixtures/order";
import { test } from "./fixtures/test";
import { viewIds } from "./fixtures/views";

const date = "2026-03-25T00:00:00Z";
const stamps = { revision: "1", createdAt: date, updatedAt: date };
const goal: GoalDto = {
  ...stamps,
  id: "01994860-38b2-7123-8316-78234be12231",
  title: "Visit Portugal",
  description: "",
  icon: "",
  color: null,
  order: 0,
};
const taskPath = `/web/api/v1/projects/${project.id}/tasks/${task.id}`;
const tableUrl = `${projectUrl}/${viewIds.table}`;
const button = (page: Page, name: string) => page.getByRole("button", { name, exact: true });
const list = (items: object[]) => ({ json: { items, total: items.length } });

function expectServerWrite(request: Request, method: string) {
  expect(request.method()).toBe(method);
  const headers = request.headers();
  expect(headers["x-milestones-csrf"]).toBe("1");
  expect(headers["x-milestones-owner"]).toBe(signedInOwner);
  expect(headers["x-milestones-ui-test-device"]).toBeUndefined();
}

async function openTask(page: Page) {
  await page.goto(tableUrl);
  await button(page, task.title).click();
  return page.getByRole("dialog", { name: "Task Details" });
}

test("can shorten a task description after the server rejects the request size", async ({
  page,
}) => {
  await setup(page, "table");
  const atFieldLimit = "é".repeat(32 * 1024);
  const shorter = atFieldLimit.slice(0, -32);
  let writes = 0;
  await page.route(taskPath, (route) => {
    const request = route.request();
    expect(request.method()).toBe("PATCH");
    expect(request.headers()["if-match"]).toBe('"12"');
    writes++;
    if (Buffer.byteLength(request.postData() ?? "") > 64 * 1024)
      return route.fulfill({
        status: 413,
        json: { code: "PAYLOAD_TOO_LARGE", error: "Request body is too large." },
      });
    expect(request.postDataJSON()).toEqual({ description: shorter });
    return route.fulfill({ json: { data: { ...task, description: shorter, revision: "13" } } });
  });
  const dialog = await openTask(page);
  const description = dialog.getByLabel("Description");
  const save = dialog.getByRole("button", { name: "Save Changes" });
  await description.fill(atFieldLimit);
  await save.click();
  await expect(dialog.getByRole("alert")).toHaveText(
    "The update is too large. Shorten the text and try again."
  );
  await expect(description).toHaveValue(atFieldLimit);
  await description.fill(shorter);
  await save.click();
  await expect(dialog).toHaveCount(0);
  expect(writes).toBe(2);
});

test("creates, assigns and removes a task label", async ({ page }) => {
  await setup(page, "table");
  const label = {
    ...stamps,
    id: "01994860-38b2-7123-8316-78234be12240",
    projectId: project.id,
    name: "Tickets",
    description: "",
  };
  const assignment = {
    ...stamps,
    id: "01994860-38b2-7123-8316-78234be12241",
    labelId: label.id,
    projectId: project.id,
    taskId: task.id,
    subtaskId: null,
  };
  const labels: object[] = [];
  let assigned: object[] = [];
  await page.route("**/available-labels?*", (route) => route.fulfill(list(labels)));
  await page.route("**/web/api/v1/labels", (route) => {
    const { color, ...input } = route.request().postDataJSON();
    expect(input).toEqual({ projectId: project.id, name: label.name });
    labels.push({ ...label, color });
    return route.fulfill({ status: 201, json: { data: labels[0] } });
  });
  await page.route(`${taskPath}/label-assignments**`, (route) => {
    const request = route.request();
    if (request.method() === "GET") return route.fulfill(list(assigned));
    if (request.method() === "DELETE") {
      expect(request.headers()["if-match"]).toBe('"1"');
      assigned = [];
      return route.fulfill({ status: 204 });
    }
    expect(request.postDataJSON()).toEqual({ labelId: label.id });
    assigned = [assignment];
    return route.fulfill({ status: 201, json: { data: assignment } });
  });
  const dialog = await openTask(page);
  await dialog.getByText("Labels", { exact: true }).click();
  await expect(dialog.getByText("No labels")).toBeVisible();
  await dialog.getByLabel("New label").fill(label.name);
  await dialog.getByRole("button", { name: "Create Label" }).click();
  const row = dialog.getByRole("list", { name: "Task labels" });
  await expect(row.getByRole("listitem")).toHaveText(label.name);
  await row.getByRole("button", { name: `Remove ${label.name}` }).click();
  await expect(dialog.getByText("No labels")).toBeVisible();
});

test("adds and deletes a task file and lists the newest activity first", async ({ page }) => {
  await setup(page, "table");
  const file = {
    ...stamps,
    id: "01994860-38b2-7123-8316-78234be12242",
    goalId: null,
    projectId: project.id,
    taskId: task.id,
    subtaskId: null,
    fileName: "ticket.txt",
    mediaType: "text/plain",
    byteSize: 2048,
  };
  let files: object[] = [];
  const contents = "Seat 12";
  await page.route(`${taskPath}/attachments**`, (route) => {
    const request = route.request();
    if (request.method() === "GET") {
      const { pathname } = new URL(request.url());
      if (pathname === `${taskPath}/attachments/${file.id}`) {
        expect(request.headers()["x-milestones-ui-test-device"]).toBe("1");
        return route.fulfill({
          contentType: file.mediaType,
          headers: { "Content-Disposition": `attachment; filename*=UTF-8''${file.fileName}` },
          body: contents,
        });
      }
      return route.fulfill(list(files));
    }
    expect(request.headers()["x-milestones-csrf"]).toBeUndefined();
    if (request.method() === "DELETE") {
      files = [];
      return route.fulfill({ status: 204 });
    }
    expect(request.postData()).toContain('filename="ticket.txt"');
    files = [file];
    return route.fulfill({ status: 201, json: { data: file } });
  });
  const entry = { actorUserId: goal.id, occurredAt: date };
  await page.route(`${taskPath}/activity?*`, (route) =>
    route.fulfill(
      list([
        { ...entry, revision: "1", action: "created", changedFields: [] },
        { ...entry, revision: "2", action: "updated", changedFields: ["trackedMinutes"] },
      ])
    )
  );
  const dialog = await openTask(page);
  await dialog.getByText("Files", { exact: true }).click();
  await dialog.getByLabel("Add File").setInputFiles({
    name: file.fileName,
    mimeType: file.mediaType,
    buffer: Buffer.from(contents),
  });
  const [download] = await Promise.all([
    page.waitForEvent("download"),
    dialog.getByRole("button", { name: /ticket\.txt 2 KB/ }).click(),
  ]);
  expect(download.suggestedFilename()).toBe(file.fileName);
  expect(await readFile(await download.path(), "utf8")).toBe(contents);
  await dialog.getByRole("button", { name: "Delete ticket.txt" }).click();
  await expect(dialog.getByText("No files")).toBeVisible();
  await dialog.getByText("Activity", { exact: true }).click();
  await expect(
    dialog.getByRole("list", { name: "Task activity" }).getByRole("listitem")
  ).toHaveText([/^Changed tracked minutes/, /^Created/]);
});

test("deletes a task only after confirmation", async ({ page }) => {
  await setup(page, "table");
  let deletes = 0;
  await page.route(taskPath, (route) => {
    expect(route.request().method()).toBe("DELETE");
    expect(route.request().headers()["if-match"]).toBe('"12"');
    deletes++;
    return route.fulfill({ status: 204 });
  });
  const dialog = await openTask(page);
  await dialog.getByRole("button", { name: "Delete Task" }).click();
  expect(deletes).toBe(0);
  await dialog.getByRole("button", { name: "Confirm Delete" }).click();
  await expect(dialog).toHaveCount(0);
  expect(deletes).toBe(1);
});

test("edits, archives and deletes goals and projects", async ({ page }) => {
  await setup(page);
  const oversizedDescription = "é".repeat(32 * 1024 + 1);
  let goals: GoalDto[] = [goal];
  let item: ProjectDto = {
    ...project,
    goalId: goal.id,
    description: `  First line\r\n${oversizedDescription}  `,
  };
  const writes: unknown[] = [];
  await page.route("**/web/api/v1/goals?*", (route) => route.fulfill(list(goals)));
  await page.route(`**/web/api/v1/goals/${goal.id}`, (route) => {
    const request = route.request();
    expect(request.headers()["if-match"]).toBe(`"${goals[0].revision}"`);
    if (request.method() === "DELETE") {
      goals = [];
      item = { ...item, goalId: null };
      return route.fulfill({ status: 204 });
    }
    writes.push(request.postDataJSON());
    goals = [{ ...goals[0], ...request.postDataJSON(), revision: "2" }];
    return route.fulfill({ json: { data: goals[0] } });
  });
  await page.route("**/web/api/v1/projects?*", (route) => {
    const archived = route.request().url().includes("archived=true");
    return route.fulfill(list(item.archived === archived ? [item] : []));
  });
  await page.route(`**/web/api/v1/projects/${project.id}`, (route) => {
    writes.push(route.request().postDataJSON());
    item = { ...item, ...route.request().postDataJSON(), revision: "13" };
    return route.fulfill({ json: { data: item } });
  });

  await page.goto(`/#/goals/${goal.id}`);
  await button(page, "Edit Goal").click();
  const goalEditor = page.getByRole("dialog", { name: "Edit Goal" });
  await goalEditor.getByLabel("Description").fill(oversizedDescription);
  await goalEditor.getByRole("button", { name: "Save Changes" }).click();
  await expect(goalEditor.getByRole("alert")).toContainText("Use at most 64 KiB of UTF-8 text");
  expect(writes).toEqual([]);
  await goalEditor.getByLabel("Description").fill("Ten days by train");
  await goalEditor.getByRole("button", { name: "Save Changes" }).click();
  await expect(page.getByRole("main").getByText("Ten days by train")).toBeVisible();

  await page.goto(tableUrl);
  await button(page, "Edit Project").click();
  const projectEditor = page.getByRole("dialog", { name: "Edit Project" });
  await projectEditor.getByLabel("Project Name").fill("Plan the trip");
  await projectEditor.getByRole("button", { name: "Save Changes" }).click();
  await expect(projectEditor).toHaveCount(0);
  await button(page, "Edit Project").click();
  await page.getByRole("dialog").getByRole("button", { name: "Archive" }).click();
  await expect(button(page, "New Task")).toHaveCount(0);
  await button(page, "Edit Project").click();
  await page.getByRole("dialog").getByRole("button", { name: "Restore" }).click();
  await expect(button(page, "New Task")).toBeEnabled();
  expect(writes).toEqual([
    { description: "Ten days by train" },
    { title: "Plan the trip" },
    { archived: true },
    { archived: false },
  ]);

  await page.goto(`/#/goals/${goal.id}`);
  await button(page, "Edit Goal").click();
  await goalEditor.getByRole("button", { name: "Delete" }).click();
  const confirm = page.getByRole("dialog", { name: "Delete Goal" });
  await expect(confirm).toContainText("Its projects stay, without a goal.");
  await confirm.getByRole("button", { name: "Delete Goal", exact: true }).click();
  await expect(page).toHaveURL(/#\/goals$/);
  await expect(page.getByText("No goals yet")).toBeVisible();
});

test("finishes a task from Home and keeps the chosen range", async ({ page }) => {
  const server = await setup(page);
  await page.route("**/web/api/v1/planning/open-tasks?*", (route) =>
    route.fulfill({
      ...list(server.task.status === "done" ? [] : [server.task]),
      headers: { "X-Milestones-Owner": "01994860-38b2-7123-8316-78234be12230" },
    })
  );
  await page.goto("/");
  await expect(page.getByText("No tasks due in this range")).toBeVisible();
  await page.getByLabel("Tasks Due range").selectOption("All Dates");
  await page.reload();
  await page.getByRole("checkbox", { name: `Mark ${task.title} done` }).click();
  await expect(page.getByText("No open tasks")).toBeVisible();
  expect(server.statusWrites).toEqual([{ ifMatch: '"12"', input: { status: "done" } }]);
});

test("controls and disconnects AI apps from Settings", async ({ page }) => {
  await setup(page);
  let settings: McpSettingsDto = { enabled: false, allowDestructive: false, projectIds: null };
  let tokens = [
    {
      id: "01994860-38b2-7123-8316-78234be12250",
      name: "Planner (MCP)",
      scopes: ["read", "write"],
      createdAt: date,
      expiresAt: "2026-04-25T00:00:00Z",
    },
  ];
  const actions: McpActionDto[] = ["create_task", "update_tasks"].map((tool, index) => ({
    id: `01994860-38b2-7123-8316-78234be1225${index + 1}`,
    tokenId: tokens[0].id,
    recordId: null,
    tool,
    outcome: "succeeded",
    occurredAt: date,
    canUndo: true,
    undoneAt: null,
  }));
  await page.route("**/web/api/v1/mcp/settings", (route) => {
    const request = route.request();
    if (request.method() === "PUT") {
      expectServerWrite(request, "PUT");
      settings = request.postDataJSON();
    }
    return route.fulfill({ json: { data: settings } });
  });
  await page.route("**/web/api/v1/mcp/actions?*", (route) => route.fulfill(list(actions)));
  await page.route("**/web/api/v1/mcp/actions/*/undo", (route) => {
    expectServerWrite(route.request(), "POST");
    if (route.request().url().includes(actions[0].id))
      return route.fulfill({
        status: 412,
        json: { error: "The record changed.", code: "PRECONDITION_FAILED" },
      });
    actions[1] = { ...actions[1], canUndo: false, undoneAt: date };
    return route.fulfill({ json: { data: { skipped: 1 } } });
  });
  await page.route("**/web/api/v1/mcp/connections", (route) => route.fulfill(list(tokens)));
  await page.route(`**/web/api/v1/mcp/connections/${tokens[0].id}`, (route) => {
    expectServerWrite(route.request(), "DELETE");
    tokens = [];
    return route.fulfill({ status: 204 });
  });
  await page.goto("/");
  await button(page, "Casey Chen menu").click();
  await button(page, "Settings").click();
  await button(page, "Connected AI Apps").click();
  const dialog = page.getByRole("dialog", { name: "Connected AI Apps" });
  await dialog.getByLabel("Let AI Apps Connect").check();
  await dialog.getByLabel("Projects").selectOption("chosen");
  await expect(dialog.getByRole("button", { name: "Save Access" })).toBeDisabled();
  await dialog.getByLabel(project.title).check();
  await dialog.getByRole("button", { name: "Save Access" }).click();
  await expect(dialog.getByText(new URL("/mcp", page.url()).href)).toBeVisible();
  expect(settings).toEqual({ enabled: true, allowDestructive: false, projectIds: [project.id] });
  await dialog.getByRole("button", { name: /^Undo create_task/ }).click();
  await expect(dialog.getByRole("alert")).toContainText("changed again since");
  await dialog.getByRole("button", { name: /^Undo update_tasks/ }).click();
  await expect(dialog.getByText("Undone")).toBeVisible();
  await expect(dialog.getByRole("alert")).toBeHidden();
  await expect(dialog.getByText("1 task was changed again since")).toBeVisible();
  await expect(dialog.getByRole("button", { name: /^Undo/ })).toHaveCount(1);
  await dialog.getByLabel("Let AI Apps Connect").uncheck();
  await dialog.getByRole("button", { name: "Save Access" }).click();
  await expect(dialog.getByText("Access is paused. Existing connections are saved.")).toBeVisible();
  await dialog.getByRole("button", { name: "Disconnect Planner (MCP)" }).click();
  await expect(dialog.getByText("No connected apps")).toBeVisible();
});

test("keeps recent changes visible and undoable when one activity row is unreadable", async ({
  page,
}) => {
  await setup(page);
  const action: McpActionDto = {
    id: "01994860-38b2-7123-8316-78234be12251",
    tokenId: crypto.randomUUID(),
    recordId: task.id,
    tool: "create_task",
    outcome: "succeeded",
    occurredAt: date,
    canUndo: true,
    undoneAt: null,
  };
  const unreadable = {
    ...action,
    id: "01994860-38b2-7123-8316-78234be12252",
    tool: "unreadable_fixture",
    occurredAt: null,
  };
  const other: McpActionDto = {
    ...action,
    id: "01994860-38b2-7123-8316-78234be12253",
    recordId: "invalid",
    tool: "update_tasks",
    outcome: "failed",
    canUndo: false,
  };
  const undoRequests: string[] = [];
  const actionsPath = "/web/api/v1/mcp/actions";
  const undoPath = `${actionsPath}/${action.id}/undo`;
  await page.route("**/web/api/v1/mcp/settings", (route) =>
    route.fulfill({ json: { data: { enabled: true, allowDestructive: false, projectIds: null } } })
  );
  await page.route("**/web/api/v1/mcp/connections", (route) => route.fulfill(list([])));
  await page.route(`**${actionsPath}?*`, (route) => {
    const newest = undoRequests.length ? { ...action, canUndo: false, undoneAt: date } : action;
    return route.fulfill(list([newest, unreadable, other]));
  });
  await page.route(`**${actionsPath}/*/undo`, (route) => {
    const request = route.request();
    expectServerWrite(request, "POST");
    undoRequests.push(new URL(request.url()).pathname);
    return route.fulfill({ json: { data: { skipped: 0 } } });
  });

  await page.goto("/");
  await button(page, "Casey Chen menu").click();
  await button(page, "Settings").click();
  await button(page, "Connected AI Apps").click();
  const dialog = page.getByRole("dialog", { name: "Connected AI Apps" });
  const history = dialog.getByRole("list", { name: "Recent changes" });
  const undoable = history.getByRole("listitem").filter({ hasText: "create_task" });
  const unaffected = history.getByRole("listitem").filter({ hasText: "update_tasks" });
  const omission = dialog
    .getByRole("status")
    .filter({ hasText: "Couldn’t display 1 change on this page." });
  await expect(omission).toBeVisible();
  await expect(history.getByRole("listitem")).toHaveCount(2);
  await expect(history.getByText("unreadable_fixture")).toHaveCount(0);
  await expect(undoable.getByText("Done", { exact: true })).toBeVisible();
  await expect(unaffected.getByText("Failed", { exact: true })).toBeVisible();
  await undoable.getByRole("button", { name: /^Undo create_task/ }).click();
  await expect(undoable.getByText("Undone", { exact: true })).toBeVisible();
  await expect(undoable.getByRole("button", { name: /^Undo/ })).toHaveCount(0);
  await expect(unaffected.getByText("Failed", { exact: true })).toBeVisible();
  await expect(omission).toBeVisible();
  expect(undoRequests).toEqual([undoPath]);
});
