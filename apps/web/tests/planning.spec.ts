import { once } from "node:events";
import { readFile } from "node:fs/promises";
import { createServer, type ServerResponse } from "node:http";
import AxeBuilder from "@axe-core/playwright";
import type {
  CreateTaskRequest,
  GoalDto,
  ProjectDto,
  RoadmapTaskDto,
  TaskDto,
} from "@milestones/contracts";
import { expect, type Locator, type Page } from "@playwright/test";
import { openPlanning } from "./fixtures/order";
import { openDisplay } from "./fixtures/screen";
import { test, unshared } from "./fixtures/test";
import { projectViews, viewIds } from "./fixtures/views";

const date = "2026-03-25T00:00:00Z";
const record = { createdAt: date, updatedAt: date, revision: "12", description: "" };
const user = {
  id: "01994860-38b2-7123-8316-78234be12230",
  username: "casey",
  displayName: "Casey Chen",
  role: "administrator",
  pending: false,
  disabled: false,
  createdAt: date,
  updatedAt: date,
};
const goal: GoalDto = {
  ...record,
  id: "01994860-38b2-7123-8316-78234be12231",
  order: 0,
  icon: "",
  color: null,
  title: "Visit Portugal",
};
const project: ProjectDto = {
  ...record,
  id: "01994860-38b2-7123-8316-78234be12232",
  icon: "",
  color: null,
  goalId: goal.id,
  title: "Lisbon",
  start: null,
  end: null,
  status: "open",
  archived: false,
  readme: "",
};
const task: TaskDto = {
  ...record,
  id: "01994860-38b2-7123-8316-78234be12233",
  projectId: project.id,
  parentTaskId: null,
  assignees: [],
  title: "Book train",
  start: null,
  end: null,
  estimate: null,
  trackedMinutes: null,
  order: 0,
  priority: "medium",
  status: "todo",
};
const projectPath = `/web/api/v1/projects/${project.id}`;
const openTasks = "**/web/api/v1/planning/open-tasks?*";
const owner = { "X-Milestones-Owner": user.id };
const viewTasksPath = `${projectPath}/views/*/tasks?*`;
const viewRevision = { "X-View-Revision": "1" };
const view = `/#/projects/${project.id}/views/${viewIds.table}`;
const list = (items: object[]) => ({ json: { items, total: items.length } });
const taskList = (items: TaskDto[]) => ({ ...list(items), headers: viewRevision });
const button = (page: Page, name: string) => page.getByRole("button", { name, exact: true });

function observeStream(page: Page) {
  return page.addInitScript(() => {
    const NativeEventSource = window.EventSource;
    let deliveries = 0;
    let terminalFailures = 0;
    window.EventSource = class extends NativeEventSource {
      constructor(url: string | URL, options?: EventSourceInit) {
        super(url, options);
        this.addEventListener("cursor", () => {
          document.documentElement.dataset.streamDeliveries = String(++deliveries);
        });
        this.addEventListener("error", () => {
          if (this.readyState === NativeEventSource.CLOSED)
            document.documentElement.dataset.streamFailures = String(++terminalFailures);
        });
      }
    };
  });
}

async function create(page: Page, kind: string, title: string) {
  await button(page, `New ${kind}`).click();
  await page.getByLabel(`${kind} Name`).fill(title);
  await button(page, `Create ${kind}`).click();
}

async function openSettings(page: Page) {
  await button(page, `${user.displayName} menu`).click();
  await button(page, "Settings").click();
  return page.getByRole("dialog", { name: "Settings" });
}

test.beforeEach(async ({ page }) => {
  await page.route("**/web/api/auth/me", (route) => route.fulfill({ json: { data: user } }));
  await page.route("**/web/api/v1/goals?*", (route) => route.fulfill(list([goal])));
  await page.route("**/web/api/v1/projects?*", (route) =>
    route.fulfill(list(route.request().url().includes("archived=true") ? [] : [project]))
  );
  await page.route(openTasks, (route) => route.fulfill({ headers: owner, ...list([]) }));
  await page.route(projectPath, (route) =>
    route.fulfill({ headers: { ETag: '"12"' }, json: { data: project } })
  );
  await page.route(viewTasksPath, (route) => route.fulfill(taskList([])));
  await page.route(`${projectPath}/views?*`, (route) =>
    route.fulfill(list(projectViews(project.id)))
  );
});

test("edits Table status in place and pastes a single supported priority", async ({ page }) => {
  let current = task;
  const writes: object[] = [];
  await page.route(viewTasksPath, (route) => route.fulfill(taskList([current])));
  await page.route(`${projectPath}/tasks/${task.id}`, (route) => {
    const request = route.request();
    expect(request.method()).toBe("PATCH");
    expect(request.headers()["if-match"]).toBe(`"${current.revision}"`);
    const changes = request.postDataJSON();
    writes.push(changes);
    current = { ...current, ...changes, revision: String(Number(current.revision) + 1) };
    return route.fulfill({ json: { data: current }, headers: { ETag: `"${current.revision}"` } });
  });
  await page.goto(view);
  const status = "Edit Status for Book train";
  const priority = page.getByRole("button", { name: /Edit Priority for Book train$/ });
  const statusCell = page.getByRole("button", { name: /Edit Status for Book train$/ });
  await statusCell.press("Enter");
  await page.getByRole("combobox", { name: status }).selectOption("done");
  await expect(statusCell).toHaveText("Done");
  await expect(statusCell).toBeFocused();
  expect(writes).toEqual([{ status: "done" }]);

  const clipboard = await priority.evaluate((element) => {
    const data = new DataTransfer();
    element.dispatchEvent(
      new ClipboardEvent("copy", { bubbles: true, cancelable: true, clipboardData: data })
    );
    return data.getData("text/plain");
  });
  expect(clipboard).toBe("Medium");
  const paste = (value: string) =>
    priority.evaluate((element, input) => {
      const data = new DataTransfer();
      data.setData("text/plain", input);
      element.dispatchEvent(
        new ClipboardEvent("paste", { bubbles: true, cancelable: true, clipboardData: data })
      );
    }, value);
  await paste("High\tLow");
  await expect(page.getByText("Paste one valid priority value.")).toBeVisible();
  expect(writes).toHaveLength(1);
  await paste("High");
  await expect(priority).toHaveText("high");
  expect(writes).toEqual([{ status: "done" }, { priority: "high" }]);
});

test("shows the active project counts and overdue deadlines on a goal", async ({ page }) => {
  const late = { ...project, end: "2000-01-02", status: "inProgress" } as const;
  const done = {
    ...late,
    id: "01994860-38b2-7123-8316-78234be12252",
    title: "Porto",
    status: "completed",
  } as const;
  const archived = {
    ...late,
    id: "01994860-38b2-7123-8316-78234be12253",
    title: "Archived Tour",
    archived: true,
  };
  await page.route("**/web/api/v1/projects?*", (route) =>
    route.fulfill(list(route.request().url().includes("archived=true") ? [archived] : [late, done]))
  );
  await openPlanning(page, () => page.goto(`/#/goals/${goal.id}`));
  await expect(page.locator(".goal-counts")).toHaveText("0Open1In Progress1Completed");
  const board = page.locator(".board");
  const lateLink = board.getByRole("link", { name: /Lisbon/ });
  const doneLink = board.getByRole("link", { name: /Porto/ });
  await expect(lateLink).toContainText("Overdue");
  await expect(lateLink.locator("time")).toHaveAttribute("datetime", late.end);
  await expect(doneLink.locator("time")).toHaveAttribute("datetime", done.end);
  await expect(doneLink).not.toContainText("Overdue");
  await expect(page.getByRole("main").getByText(archived.title)).toHaveCount(0);
});

test("adds a task from the Table footer and refreshes the saved view", async ({ page }) => {
  const created = {
    ...task,
    id: "01994860-38b2-7123-8316-78234be12239",
    title: "Print train tickets",
    order: 1,
  };
  let tasks = [task];
  await page.route(viewTasksPath, (route) => route.fulfill(taskList(tasks)));
  await page.route(`${projectPath}/tasks`, (route) => {
    expect(route.request().method()).toBe("POST");
    expect(route.request().headers()["if-match"]).toBe('"12"');
    expect(route.request().postDataJSON()).toEqual({ title: created.title });
    tasks = [...tasks, created];
    return route.fulfill({ status: 201, json: { data: created } });
  });

  await page.goto(view);
  const footer = button(page, "Add Task");
  await expect(button(page, task.title)).toBeVisible();
  await footer.press("Enter");
  const editor = page.getByRole("dialog", { name: "New Task" });
  await editor.getByLabel("Task Name").fill(created.title);
  await editor.getByRole("button", { name: "Create Task" }).click();
  await expect(editor).toHaveCount(0);
  await expect(button(page, created.title)).toBeVisible();
  await expect(page).toHaveURL(new RegExp(`${viewIds.table}$`));
});

test("creates a Done task in one request from a filtered Table group", async ({ page }) => {
  const done = { ...task, status: "done" } as const;
  const title = "Print train tickets";
  const created = { ...done, id: "01994860-38b2-7123-8316-78234be12239", title };
  const filter = "status:done";
  const filteredView = `${view}?group=status&filter=${encodeURIComponent(filter)}`;
  const writes: CreateTaskRequest[] = [];
  let tasks = [done];
  await page.route(viewTasksPath, (route) => {
    expect(new URL(route.request().url()).searchParams.get("filter")).toBe(filter);
    return route.fulfill(taskList(tasks));
  });
  await page.route(`${projectPath}/tasks`, (route) => {
    const request = route.request();
    expect(request.method()).toBe("POST");
    expect(request.headers()["if-match"]).toBe('"12"');
    writes.push(request.postDataJSON());
    tasks = [...tasks, created];
    return route.fulfill({ status: 201, json: { data: created } });
  });

  await page.goto(filteredView);
  await button(page, "Done 1 task").click();
  await expect(button(page, task.title)).toBeHidden();
  await button(page, "Add Task to Done").press("Enter");
  const dialog = page.getByRole("dialog", { name: "New Task" });
  await expect(dialog.getByLabel("Status", { exact: true })).toHaveValue("Done");
  await expect(dialog.getByLabel("Status", { exact: true })).not.toBeEditable();
  await dialog.getByLabel("Task Name").fill(title);
  await dialog.getByRole("button", { name: "Create Task" }).press("Enter");
  await expect(dialog).toHaveCount(0);
  await expect(button(page, "Done 2 tasks")).toBeVisible();
  await expect(button(page, title)).toBeVisible();
  await expect(page).toHaveURL(new RegExp(`filter=${encodeURIComponent(filter)}$`));
  expect(writes).toEqual([{ title, status: "done" }]);
});

test("recovers a stale priority-group create without leaving a row", async ({ page }) => {
  const high = { ...task, priority: "high" } as const;
  const title = "Reserve seats";
  const created = { ...high, id: "01994860-38b2-7123-8316-78234be12239", title };
  const writes: { input: CreateTaskRequest; ifMatch: string }[] = [];
  let tasks = [high];
  let revision = "12";
  await page.route(projectPath, (route) =>
    route.fulfill({ headers: { ETag: `"${revision}"` }, json: { data: { ...project, revision } } })
  );
  await page.route(viewTasksPath, (route) => route.fulfill(taskList(tasks)));
  await page.route(`${projectPath}/tasks`, (route) => {
    const request = route.request();
    expect(request.method()).toBe("POST");
    writes.push({ ifMatch: request.headers()["if-match"], input: request.postDataJSON() });
    if (revision === "12") {
      revision = "13";
      return route.fulfill({ status: 412 });
    }
    tasks = [...tasks, created];
    return route.fulfill({ status: 201, json: { data: created } });
  });

  await page.goto(`${view}?group=priority`);
  const add = button(page, "Add Task to High");
  const dialog = page.getByRole("dialog", { name: "New Task" });
  const create = dialog.getByRole("button", { name: "Create Task" });
  await add.click();
  await expect(dialog.getByLabel("Priority", { exact: true })).toHaveValue("High");
  await dialog.getByLabel("Task Name").fill(title);
  await create.click();
  await expect(dialog.getByRole("alert")).toHaveText(
    "The workspace changed. Refresh before trying again."
  );
  await expect(create).toBeDisabled();
  expect(tasks).toEqual([high]);
  await dialog.getByRole("button", { name: "Refresh" }).click();
  await expect(button(page, "High 1 task")).toBeVisible();
  await expect(button(page, title)).toHaveCount(0);

  await add.click();
  await dialog.getByLabel("Task Name").fill(title);
  await create.click();
  await expect(button(page, "High 2 tasks")).toBeVisible();
  await expect(button(page, title)).toBeVisible();
  await expect(page).toHaveURL(/group=priority$/);
  expect(writes).toEqual([
    { ifMatch: '"12"', input: { title, priority: "high" } },
    { ifMatch: '"13"', input: { title, priority: "high" } },
  ]);
});

test("Table opens subtasks on demand, retries a failed read, and opens the existing editor", async ({
  page,
}) => {
  const child: TaskDto = {
    ...task,
    id: "01994860-38b2-7123-8316-78234be12234",
    parentTaskId: task.id,
    assignees: [],
    title: "Compare train times",
  };
  let requests = 0;
  await page.route(viewTasksPath, (route) => route.fulfill(taskList([task])));
  await page.route(`${projectPath}/tasks/${task.id}/subtasks?*`, (route) => {
    expect(route.request().headers()["x-milestones-owner"]).toBe(user.id);
    requests++;
    return route.fulfill(requests === 1 ? { status: 500 } : list([child]));
  });
  await openPlanning(page, () => page.goto(view));
  const expand = button(page, `Expand subtasks for ${task.title}`);
  await expect(expand).toBeVisible();
  expect(requests).toBe(0);
  await expand.press("Enter");
  await expect(page.getByText("Couldn’t load subtasks.")).toBeVisible();
  await button(page, "Retry Subtasks").click();
  const subtasks = page.getByRole("list", { name: "Subtask List" });
  const taskButton = subtasks.getByRole("button", { name: child.title });
  await expect(taskButton).toBeEnabled();
  expect(requests).toBe(2);
  await taskButton.click();
  const editor = page.getByRole("dialog", { name: "Subtask Details" });
  await expect(editor.getByLabel("Task title")).toHaveValue(child.title);
  await editor.getByRole("button", { name: "Cancel" }).click();
  await button(page, `Collapse subtasks for ${task.title}`).click();
  await expect(subtasks).toHaveCount(0);
  await expect(expand).toHaveAttribute("aria-expanded", "false");
});

test("searches the whole signed-in workspace and opens an exact task", async ({ page }) => {
  const scope = { ...owner, ETag: '"12"' };
  const { id, projectId, title, revision } = task;
  const requests: string[] = [];
  await page.route("**/web/api/v1/changes/stream", (route) =>
    route.fulfill({ contentType: "text/event-stream", body: "retry: 60000\n\n" })
  );
  await page.route("**/web/api/v1/search?*", (route) => {
    expect(route.request().headers()["x-milestones-owner"]).toBe(user.id);
    const query = new URL(route.request().url()).searchParams;
    requests.push(query.toString());
    if (query.get("q") === "!")
      return route.fulfill({ status: 400, json: { error: "Enter search terms." } });
    return route.fulfill(
      list([
        { kind: "goal", id: goal.id, title: goal.title, revision: goal.revision },
        { kind: "project", id: project.id, title: project.title, revision: project.revision },
        { kind: "task", id, projectId, title, revision },
      ])
    );
  });
  await page.route(`${projectPath}/tasks/${id}`, (route) => {
    expect(route.request().headers()["x-milestones-owner"]).toBe(user.id);
    return route.fulfill({ headers: scope, json: { data: task } });
  });
  await page.goto("/");
  await expect(button(page, "Search")).toBeEnabled();
  await page.keyboard.press("Control+k");
  const search = page.getByRole("dialog", { name: "Search" });
  const input = search.getByRole("searchbox", { name: "Search tasks, projects and goals" });
  await expect(input).toBeFocused();
  await input.fill("!");
  await input.press("Enter");
  await expect(search.getByRole("alert")).toContainText("one to eight words");
  await input.fill("travel");
  await input.press("Enter");
  await expect(
    search.getByRole("region", { name: "Goals" }).getByRole("link", { name: goal.title })
  ).toHaveAttribute("href", `#/goals/${goal.id}`);
  await expect(
    search.getByRole("region", { name: "Projects" }).getByRole("link", { name: project.title })
  ).toHaveAttribute("href", `#/projects/${project.id}`);
  await search.getByRole("region", { name: "Tasks" }).getByRole("button", { name: title }).click();
  await expect(search).toHaveCount(0);
  await expect(
    page.getByRole("dialog", { name: "Task Details" }).getByLabel("Task title")
  ).toHaveValue(title);
  expect(requests).toEqual(["limit=15&offset=0&q=%21", "limit=15&offset=0&q=travel"]);
});

test("shows verified account details in phone Settings without requesting them again", async ({
  page,
}) => {
  await page.setViewportSize({ width: 390, height: 844 });
  const email = `${"a".repeat(64)}@${"b".repeat(63)}.example.com`;
  const methods: string[] = [];
  // A terminal stream error independently rechecks the session.
  await page.route("**/web/api/v1/changes/stream", (route) =>
    route.fulfill({ contentType: "text/event-stream", body: "retry: 60000\n\n" })
  );
  await page.route("**/web/api/auth/me", (route) => {
    methods.push(route.request().method());
    return route.fulfill({ json: { data: { ...user, email } } });
  });
  await page.goto(view);
  await expect(button(page, `${user.displayName} menu`)).toBeVisible();
  const settings = await openSettings(page);
  await expect(settings.getByRole("heading", { name: "Account" })).toBeVisible();
  await expect(settings.getByText(user.displayName, { exact: true })).toBeVisible();
  await expect(settings.getByText(user.username, { exact: true })).toBeVisible();
  await expect(settings.getByText(email, { exact: true })).toBeVisible();
  expect(await settings.evaluate((element) => element.scrollWidth)).toBe(
    await settings.evaluate((element) => element.clientWidth)
  );
  expect(methods).toEqual(["GET"]);
  await page.context().setOffline(true);
  await expect(settings.getByText(email, { exact: true })).toHaveCount(0);
  await expect(settings.getByLabel("Theme")).toBeVisible();
});

test("shows the paler logo only on dark screens", async ({ page }) => {
  await page.goto(view);
  const html = page.locator("html");
  const logo = page.locator(".wordmark .logo");
  const image = () => logo.evaluate((element) => getComputedStyle(element).backgroundImage);
  await expect(html).toHaveAttribute("data-theme", "System");
  await page.emulateMedia({ colorScheme: "light" });
  const light = await image();
  await page.emulateMedia({ colorScheme: "dark" });
  const dark = await image();
  expect(light).toContain("url(");
  expect(dark).toContain("url(");
  expect(dark).not.toBe(light);

  const settings = await openSettings(page);
  await settings.getByLabel("Theme").selectOption("Light");
  await expect(html).toHaveAttribute("data-theme", "Light");
  expect(await image()).toBe(light);
  await page.emulateMedia({ colorScheme: "light" });
  await settings.getByLabel("Theme").selectOption("Dark");
  await expect(html).toHaveAttribute("data-theme", "Dark");
  expect(await image()).toBe(dark);
});

test("previews signed-in appearance and persists it only on Done", async ({ page }) => {
  await page.goto(view);
  const html = page.locator("html");
  await expect(html).toHaveAttribute("data-theme", "System");
  const saved = () =>
    page.evaluate(() => JSON.parse(localStorage.getItem("milestones.appearance") ?? "null"));
  expect(await saved()).toBeNull();

  const settings = await openSettings(page);
  await expect(settings.getByText("Verified Email", { exact: true })).toHaveCount(0);
  await settings.getByLabel("Theme").selectOption("Dark");
  await settings.getByLabel("Density").selectOption("Comfortable");
  await expect(html).toHaveAttribute("data-theme", "Dark");
  await expect(html).toHaveAttribute("data-density", "Comfortable");
  expect(await saved()).toBeNull();
  await page.keyboard.press("Escape");
  await expect(settings).toHaveCount(0);
  await expect(html).toHaveAttribute("data-theme", "Dark");
  expect(await saved()).toBeNull();

  await openSettings(page);
  await expect(settings.getByLabel("Theme")).toHaveValue("Dark");
  await expect(settings.getByLabel("Density")).toHaveValue("Comfortable");
  await settings.getByRole("button", { name: "Done" }).click();
  expect(await saved()).toEqual({ theme: "Dark", density: "Comfortable" });
  expect(await page.evaluate(() => localStorage.getItem("milestones.workspace"))).toBeNull();

  await page.reload();
  await expect(html).toHaveAttribute("data-theme", "Dark");
  await expect(html).toHaveAttribute("data-density", "Comfortable");
  await expect(html).toHaveCSS("color-scheme", "dark");
  await openSettings(page);
  await expect(settings.getByLabel("Theme")).toHaveValue("Dark");
  await expect(settings.getByLabel("Density")).toHaveValue("Comfortable");
});

test("uses default appearance for malformed saved settings", async ({ page }) => {
  await page.addInitScript(() => {
    localStorage.setItem(
      "milestones.appearance",
      JSON.stringify({ theme: "Dark", density: "Comfortable", extra: true })
    );
  });
  await page.goto(view);
  const settings = await openSettings(page);
  await expect(settings.getByLabel("Theme")).toHaveValue("System");
  await expect(settings.getByLabel("Density")).toHaveValue("Compact");
});

test("applies appearance for the current workspace when local storage is denied", async ({
  page,
}) => {
  await page.addInitScript(() => {
    Object.defineProperty(window, "localStorage", {
      get() {
        throw new DOMException("Storage denied", "SecurityError");
      },
    });
  });
  await page.goto(view);
  const settings = await openSettings(page);
  await expect(settings.getByLabel("Theme")).toHaveValue("System");
  await settings.getByLabel("Theme").selectOption("Dark");
  await settings.getByRole("button", { name: "Done" }).click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "Dark");
  await page.reload();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "System");
});

test("refreshes signed-in planning from streamed changes without replacing drafts", async ({
  baseURL,
  page,
}) => {
  const connections: ServerResponse[] = [];
  const server = createServer((_request, response) => {
    response.writeHead(200, { "Content-Type": "text/event-stream", "Cache-Control": "no-store" });
    response.write("retry: 10\n\n");
    connections.push(response);
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const address = server.address();
  if (!address || typeof address === "string") throw new Error("Expected a loopback stream port");

  const releaseRead = Promise.withResolvers<void>();
  const releaseWrite = Promise.withResolvers<void>();
  try {
    if (!baseURL) throw new Error("Expected a preview origin");
    await page.context().addCookies([{ name: "test_session", value: "signed-in", url: baseURL }]);
    await observeStream(page);
    await page.route("**/web/api/v1/changes/stream", async (route) => {
      expect(await route.request().headerValue("cookie")).toContain("test_session=signed-in");
      await route.continue({ url: `http://127.0.0.1:${address.port}/cursor` });
    });
    const root = page.locator("html");
    let stored = task;
    let reads = 0;
    let failNextRead = false;
    let savedFilter = "";
    await page.route(viewTasksPath, async (route) => {
      const snapshot = stored;
      if (++reads === 1) await releaseRead.promise;
      if (failNextRead) {
        failNextRead = false;
        return route.fulfill({ status: 503 });
      }
      await route.fulfill(taskList([snapshot]));
    });
    await page.route(`${projectPath}/views?*`, (route) =>
      route.fulfill(
        list(
          projectViews(project.id).map((item) =>
            item.id === viewIds.table ? { ...item, filter: savedFilter } : item
          )
        )
      )
    );
    const write = Promise.withResolvers<string | undefined>();
    await page.route(`${projectPath}/tasks/${task.id}`, async (route) => {
      expect(route.request().method()).toBe("PATCH");
      write.resolve(route.request().headers()["if-match"]);
      await releaseWrite.promise;
      await route.fulfill({ status: 412 });
    });

    await page.goto(view);
    await expect.poll(() => reads).toBe(1);
    await expect.poll(() => connections.length).toBe(1);
    stored = { ...task, title: "Buy tickets", revision: "13" };
    connections[0].write("event: cursor\ndata: 9007199254740992\n\n");
    await expect(root).toHaveAttribute("data-stream-deliveries", "1");
    releaseRead.resolve();
    await expect(button(page, stored.title)).toBeVisible();
    expect(reads).toBe(2);

    connections[0].end();
    await expect.poll(() => connections.length).toBe(2);
    connections[1].write(
      "event: cursor\ndata: 9007199254740992\n\nevent: cursor\ndata: invalid\n\n"
    );
    await expect(root).toHaveAttribute("data-stream-deliveries", "3");
    const filter = page.getByRole("combobox", { name: "Filter tasks" });
    await filter.fill("status:done");
    await button(page, stored.title).click();
    expect(reads).toBe(2);

    const dialog = page.getByRole("dialog");
    await dialog.getByLabel("Task title").fill("Private unsaved title");
    await button(page, "Save Changes").click();
    expect(await write.promise).toBe('"13"');
    stored = { ...stored, title: "Tickets confirmed", revision: "14" };
    savedFilter = "status:todo";
    connections[1].write("event: cursor\ndata: 9007199254740993\n\n");
    await expect(root).toHaveAttribute("data-stream-deliveries", "4");
    await expect(dialog.getByLabel("Task title")).toHaveValue("Private unsaved title");
    expect(reads).toBe(2);
    releaseWrite.resolve();
    await expect(dialog.getByRole("alert")).toContainText("task changed");
    await expect(dialog.getByLabel("Task title")).toHaveValue("Private unsaved title");
    failNextRead = true;
    await button(page, "Cancel").click();
    await expect(page.getByRole("alert")).toContainText("items may be out of date");
    connections[1].write("event: cursor\ndata: 9007199254740993\n\n");
    await expect(root).toHaveAttribute("data-stream-deliveries", "5");
    await expect(button(page, stored.title)).toBeVisible();
    expect(reads).toBe(4);
    await expect(filter).toHaveValue("status:done");

    await button(page, "Apply").click();
    await expect(page).toHaveURL(/filter=status%3Adone/);
    await button(page, "Clear").click();
    await expect(filter).toHaveValue("");
    await filter.fill("status:done");

    const tasks = [
      stored,
      ...Array.from(
        { length: 100 },
        (_, index): TaskDto => ({
          ...task,
          id: `01994860-38b2-7123-8316-${index.toString(16).padStart(12, "0")}`,
          title: `Planning task ${index + 1}`,
          order: index + 1,
        })
      ),
    ];
    const boardPages: number[] = [];
    const roadmapPages: number[] = [];
    const pageOffset = (uri: string) => Number(new URL(uri).searchParams.get("offset"));
    await page.route(`${projectPath}/views/${viewIds.board}/tasks?*`, (route) => {
      const offset = pageOffset(route.request().url());
      boardPages.push(offset);
      return route.fulfill({
        headers: viewRevision,
        json: { items: tasks.slice(offset, offset + 100), total: tasks.length },
      });
    });
    await page.route(`${projectPath}/views/${viewIds.roadmap}/roadmap-tasks?*`, (route) => {
      const offset = pageOffset(route.request().url());
      roadmapPages.push(offset);
      const items: RoadmapTaskDto[] = tasks.slice(offset, offset + 100).map((task) => ({
        task,
        start: null,
        end: null,
      }));
      return route.fulfill({ headers: viewRevision, json: { items, total: tasks.length } });
    });
    await page.route(`${projectPath}/task-dependencies?*`, (route) => route.fulfill(list([])));
    await page.getByRole("link", { name: "Board" }).click();
    await expect(page.locator("[data-board-card]")).toHaveCount(101);
    expect(boardPages).toEqual([0, 100]);
    await expect(filter).toHaveValue("");
    await page.getByRole("link", { name: "Roadmap" }).click();
    await expect(page.locator(".timeline-schedule")).toHaveCount(101);
    expect(roadmapPages).toEqual([0, 100]);
    expect(connections).toHaveLength(2);
    expect(connections[1].destroyed).toBe(false);

    tasks[0] = { ...stored, title: "Tickets ready" };
    connections[1].write("event: cursor\ndata: 9007199254740994\n\n");
    await expect(button(page, "Schedule Tickets ready")).toBeVisible();
    expect(roadmapPages).toEqual([0, 100, 0, 100]);
    expect(boardPages).toEqual([0, 100]);
    expect(connections).toHaveLength(2);

    await button(page, "Casey Chen menu").click();
    await page.route("**/web/api/auth/me", (route) => route.fulfill({ status: 401 }));
    await page.route("**/web/api/auth/logout", (route) => route.fulfill({ status: 204 }));
    await page.route("**/web/api/auth/setup", (route) =>
      route.fulfill({
        json: {
          data: {
            needsSetup: false,
            registration: "off",
            methods: ["password"],
            passwordMinLength: 15,
            passwordRecovery: false,
            emailCaptcha: false,
            administratorPasswordEnrollment: false,
            administratorMfaReset: false,
            endToEndByDefault: false,
            accessTokenChoice: false,
          },
        },
      })
    );
    await button(page, "Sign Out").click();
    await expect(page.getByRole("heading", { name: "Sign In" })).toBeVisible();
    await expect.poll(() => connections[1].destroyed).toBe(true);
  } finally {
    releaseRead.resolve();
    releaseWrite.resolve();
    server.closeAllConnections();
    server.close();
  }
});

test("recovers from terminal stream errors without dropping the signed-in workspace", async ({
  page,
}) => {
  test.setTimeout(60_000);
  await page.clock.install();
  await observeStream(page);
  const releaseFirstError = Promise.withResolvers<void>();
  let checks = 0;
  await page.route("**/web/api/auth/me", (route) =>
    route.fulfill(++checks === 1 ? { json: { data: user } } : { status: 503 })
  );
  let connections = 0;
  let stored = task;
  const delays = [1000, 2000, 4000, 8000, 16000, 30000, 30000];
  await page.route("**/web/api/v1/changes/stream", async (route) => {
    if (++connections === 1) {
      await releaseFirstError.promise;
      return route.fulfill({ status: 429 });
    }
    if (connections <= delays.length) return route.fulfill({ status: 503 });
    stored = { ...task, title: "Train booking updated", revision: "13" };
    return route.fulfill({
      contentType: "text/event-stream",
      body: "retry: 60000\n\nevent: cursor\ndata: 42\n\n",
    });
  });
  await page.route(viewTasksPath, (route) => route.fulfill(taskList([stored])));
  try {
    await openPlanning(page, () => page.goto(view));
    await expect(button(page, task.title)).toBeVisible();
    // Let the workspace mount before pausing the clock that drives stream retries.
    await page.clock.pauseAt(new Date(Date.now() + 60_000));
  } finally {
    releaseFirstError.resolve();
  }
  await expect.poll(() => checks).toBe(2);
  await expect(button(page, task.title)).toBeVisible();
  const root = page.locator("html");
  for (const [index, delay] of delays.entries()) {
    await expect(root).toHaveAttribute("data-stream-failures", String(index + 1));
    await page.clock.fastForward(delay);
  }
  await expect(root).toHaveAttribute("data-stream-deliveries", "1");
  await page.clock.resume();
  await expect(button(page, "Train booking updated")).toBeVisible();
  expect(connections).toBe(delays.length + 1);
  expect(checks).toBe(2);
});

test("keeps a foreground session expiry authoritative during a terminal stream error", async ({
  page,
}) => {
  const releaseStream = Promise.withResolvers<void>();
  const setupStarted = Promise.withResolvers<void>();
  const releaseSetup = Promise.withResolvers<void>();
  let checks = 0;
  await page.route("**/web/api/auth/me", (route) => {
    if (++checks === 1) return route.fulfill({ json: { data: user } });
    return route.fulfill({ status: checks === 2 ? 401 : 503 });
  });
  await page.route("**/web/api/auth/setup", async (route) => {
    setupStarted.resolve();
    await releaseSetup.promise;
    return route.fulfill({
      json: {
        data: {
          needsSetup: false,
          registration: "off",
          methods: ["password"],
          passwordMinLength: 15,
          passwordRecovery: false,
          emailCaptcha: false,
          administratorPasswordEnrollment: false,
          administratorMfaReset: false,
          endToEndByDefault: false,
          accessTokenChoice: false,
        },
      },
    });
  });
  await page.route("**/web/api/v1/changes/stream", async (route) => {
    await releaseStream.promise;
    return route.fulfill({ status: 503 });
  });
  await page.route(viewTasksPath, (route) => route.fulfill(taskList([task])));
  try {
    await openPlanning(page, () => page.goto(view));
    await expect(button(page, task.title)).toBeVisible();
    await page.evaluate(() => window.dispatchEvent(new Event("focus")));
    await setupStarted.promise;
    await expect(button(page, task.title)).toHaveCount(0);
    releaseStream.resolve();
    releaseSetup.resolve();
    await expect(page.getByRole("heading", { name: "Sign In" })).toBeVisible();
    expect(checks).toBe(2);
  } finally {
    releaseStream.resolve();
    releaseSetup.resolve();
  }
});

for (const denial of [401, 403]) {
  test(`clears planning after a background session check returns ${denial}`, async ({ page }) => {
    const releaseStream = Promise.withResolvers<void>();
    const releaseSetup = Promise.withResolvers<void>();
    const setupStarted = Promise.withResolvers<void>();
    let checks = 0;
    let setupChecks = 0;
    await page.route("**/web/api/auth/me", (route) =>
      route.fulfill(++checks === 1 ? { json: { data: user } } : { status: denial })
    );
    await page.route("**/web/api/auth/setup", async (route) => {
      setupChecks++;
      setupStarted.resolve();
      await releaseSetup.promise;
      return route.fulfill({ status: 503 });
    });
    await page.route("**/web/api/v1/changes/stream", async (route) => {
      await releaseStream.promise;
      return route.fulfill({ status: 503 });
    });
    await page.route(viewTasksPath, (route) => route.fulfill(taskList([task])));
    const planningTask = button(page, task.title);
    try {
      await openPlanning(page, () => page.goto(view));
      await expect(planningTask).toBeVisible();
      releaseStream.resolve();
      if (denial === 401) {
        await setupStarted.promise;
        await expect(planningTask).toHaveCount(0);
        await expect(page.getByRole("status")).toHaveText("Checking your session…");
      }
      releaseSetup.resolve();
      await expect(page.getByRole("alert")).toContainText("sign-in service");
      await expect(planningTask).toHaveCount(0);
      expect(setupChecks).toBe(denial === 401 ? 1 : 0);
    } finally {
      releaseStream.resolve();
      releaseSetup.resolve();
    }
  });
}

test("ignores setup from a denied session superseded by another account", async ({ page }) => {
  const releaseStream = Promise.withResolvers<void>();
  const releaseSetup = Promise.withResolvers<void>();
  const setupStarted = Promise.withResolvers<void>();
  const next = {
    ...user,
    id: "01994860-38b2-7123-8316-78234be12237",
    username: "robin",
    displayName: "Robin Li",
  };
  let checks = 0;
  await page.route("**/web/api/auth/me", (route) => {
    if (++checks === 1) return route.fulfill({ json: { data: user } });
    if (checks === 2) return route.fulfill({ status: 401 });
    return route.fulfill({ json: { data: next } });
  });
  await page.route("**/web/api/auth/setup", async (route) => {
    setupStarted.resolve();
    await releaseSetup.promise;
    return route.fulfill({
      json: {
        data: {
          needsSetup: false,
          methods: ["password"],
          registration: "off",
          passwordMinLength: 15,
          passwordRecovery: false,
          emailCaptcha: false,
          administratorPasswordEnrollment: false,
          administratorMfaReset: false,
          endToEndByDefault: false,
          accessTokenChoice: false,
        },
      },
    });
  });
  await page.route("**/web/api/v1/changes/stream", async (route) => {
    await releaseStream.promise;
    return route.fulfill({ status: 503 });
  });
  try {
    await page.goto(view);
    await expect(button(page, "Casey Chen menu")).toBeVisible();
    releaseStream.resolve();
    await setupStarted.promise;
    await expect(button(page, "Casey Chen menu")).toHaveCount(0);
    await page.evaluate(() => {
      const channel = new BroadcastChannel("milestones.session");
      channel.postMessage("changed");
      channel.close();
    });
    const account = button(page, "Robin Li menu");
    await expect(account).toBeVisible();
    const finished = page.waitForEvent("requestfinished", (request) =>
      request.url().endsWith("/web/api/auth/setup")
    );
    releaseSetup.resolve();
    await finished;
    await expect(account).toBeVisible();
    await expect(page.getByRole("heading", { name: "Sign In" })).toHaveCount(0);
  } finally {
    releaseStream.resolve();
    releaseSetup.resolve();
  }
});

test("creates linked items, reopens the project on reload and signs out on a phone", async ({
  page,
}) => {
  test.setTimeout(90_000);
  const goals: GoalDto[] = [];
  const projects: ProjectDto[] = [];
  const tasks: TaskDto[] = [];
  await page.route("**/web/api/v1/goals**", (route) => {
    if (route.request().method() === "GET") return route.fulfill(list(goals));
    expect(route.request().postDataJSON()).toEqual({ title: goal.title });
    goals.push(goal);
    return route.fulfill({ status: 201, json: { data: goal } });
  });
  await page.route(/\/web\/api\/v1\/projects(?:\?.*)?$/, (route) => {
    if (route.request().method() === "GET")
      return route.fulfill(list(route.request().url().includes("archived=true") ? [] : projects));
    expect(route.request().postDataJSON()).toEqual({
      title: project.title,
      goalId: goal.id,
      initialLayout: "table",
    });
    projects.push(project);
    return route.fulfill({ status: 201, json: { data: project } });
  });
  await page.route(viewTasksPath, (route) => route.fulfill(taskList(tasks)));
  await page.route(`${projectPath}/tasks`, (route) => {
    expect(route.request().postDataJSON()).toEqual({ title: task.title });
    expect(route.request().headers()["if-match"]).toBe('"12"');
    tasks.push(task);
    return route.fulfill({ status: 201, json: { data: task } });
  });
  await openPlanning(page, () => page.goto("/"));
  await expect(page.getByText("No goals yet")).toBeVisible();
  await expect(page.getByText("Jane Doe")).toHaveCount(0);
  await button(page, "Add Goal").click();
  await page.getByLabel("Goal Name").fill(goal.title);
  await button(page, "Create Goal").click();
  await expect(page.getByRole("heading", { name: goal.title })).toBeVisible();
  await create(page, "Project", project.title);
  await expect(page.getByRole("heading", { name: project.title })).toBeVisible();
  await create(page, "Task", task.title);
  await expect(page.getByText(task.title)).toBeVisible();
  await openPlanning(page, () => page.reload());
  await expect(page.getByText(task.title)).toBeVisible();
  expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
  await page.setViewportSize({ width: 390, height: 844 });
  await page
    .getByRole("navigation", { name: "Mobile navigation" })
    .getByRole("link", { name: "Home" })
    .click();
  await expect(page.getByRole("link", { name: /^Visit Portugal/ })).toBeVisible();
  expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
  const menu = button(page, "Casey Chen menu");
  await menu.click();
  await button(page, "Settings").click();
  await page.getByLabel("Theme").selectOption("Dark");
  await button(page, "Done").click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "Dark");
  await menu.click();
  await button(page, "Help").click();
  await expect(page.getByRole("heading", { name: "Keyboard Shortcuts" })).toBeVisible();
  await page.keyboard.press("Escape");
  await menu.click();
  await page.route("**/web/api/auth/me", (route) => route.fulfill({ status: 401 }));
  await page.route("**/web/api/auth/logout", (route) => route.fulfill({ status: 204 }));
  await page.route("**/web/api/auth/setup", (route) =>
    route.fulfill({
      json: {
        data: {
          needsSetup: false,
          registration: "off",
          methods: ["password"],
          passwordMinLength: 15,
          passwordRecovery: false,
          emailCaptcha: false,
          administratorPasswordEnrollment: false,
          administratorMfaReset: false,
          endToEndByDefault: false,
          accessTokenChoice: false,
        },
      },
    })
  );
  await button(page, "Sign Out").click();
  await expect(page.getByRole("heading", { name: "Sign In" })).toBeVisible();
  await expect(page.getByText(goal.title)).toHaveCount(0);
  await expect(page.locator("html")).not.toHaveAttribute("data-theme", "Dark");
  expect(
    await page.evaluate(() => ({
      keys: Object.keys(localStorage),
      appearance: JSON.parse(localStorage.getItem("milestones.appearance") ?? "null"),
      sessionEntries: sessionStorage.length,
    }))
  ).toEqual({
    keys: ["milestones.appearance"],
    appearance: { theme: "Dark", density: "Compact" },
    sessionEntries: 0,
  });
});

test("keeps unassigned projects visible, pages through tasks and never replays a stale write", async ({
  page,
}) => {
  test.setTimeout(60_000);
  let writes = 0;
  const offsets: number[] = [];
  let changed = false;
  await page.route("**/web/api/v1/projects?*", (route) =>
    route.fulfill(
      list(route.request().url().includes("archived=true") ? [] : [{ ...project, goalId: null }])
    )
  );
  await page.route(viewTasksPath, (route) => {
    const offset = Number(new URL(route.request().url()).searchParams.get("offset"));
    offsets.push(offset);
    return route.fulfill({
      headers: viewRevision,
      json: {
        items: [
          offset
            ? { ...task, id: "01994860-38b2-7123-8316-78234be12234", title: "Find a guide" }
            : task,
        ],
        total: changed && offset ? 3 : 2,
      },
    });
  });
  await page.route(`${projectPath}/tasks`, (route) => {
    writes++;
    return route.fulfill({ status: 412 });
  });
  await openPlanning(page, () => page.goto("/"));
  await page.getByLabel("Project status").selectOption("All");
  const secondPage = page.waitForResponse((response) => {
    const url = new URL(response.url());
    return (
      response.ok() &&
      url.pathname.startsWith(`${projectPath}/views/`) &&
      url.pathname.endsWith("/tasks") &&
      url.searchParams.get("offset") === "1"
    );
  });
  await page
    .getByRole("main")
    .getByRole("link", { name: /Lisbon/ })
    .click();
  await secondPage;
  await expect(page.getByText("Find a guide")).toBeVisible();
  expect(offsets).toEqual([0, 1]);
  await create(page, "Task", "New reservation");
  await expect(page.getByRole("alert")).toContainText("workspace changed");
  await expect(button(page, "Create Task")).toBeDisabled();
  changed = true;
  await page.getByRole("dialog").getByRole("button", { name: "Refresh" }).click();
  await expect(page.getByRole("alert")).toContainText("out of date");
  await expect(button(page, "New Task")).toBeDisabled();
  await expect(page.getByText(task.title)).toBeVisible();
  changed = false;
  await button(page, "Try Again").click();
  await expect(button(page, "New Task")).toBeEnabled();
  expect(writes).toEqual(1);
});

test("a planning 401 hides private data before the account recheck completes", async ({ page }) => {
  await page.route(viewTasksPath, (route) => route.fulfill(taskList([task])));
  await page.goto(view);
  await expect(page.getByText(task.title)).toBeVisible();
  const check = Promise.withResolvers<void>();
  await page.route("**/web/api/auth/me", async (route) => {
    await check.promise;
    await route.fulfill({ json: { data: { ...user, disabled: true } } });
  });
  await page.route("**/web/api/v1/**", (route) => route.fulfill({ status: 401 }));
  await button(page, "Refresh").click();
  await expect(page.getByText(task.title)).toHaveCount(0);
  await expect(page.getByText(goal.title)).toHaveCount(0);
  check.resolve();
  await expect(page.getByText(/account is disabled/)).toBeVisible();
  await expect(button(page, "New Task")).toHaveCount(0);
});

async function selectComparisonItem(
  page: Page,
  name: string | RegExp,
  field: "goalIds" | "projectIds",
  id: string
) {
  const checkbox = page.getByRole("checkbox", { name, exact: true });
  await checkbox.click();
  await expect(page).toHaveURL((url) => {
    const query = new URLSearchParams(url.hash.split("?")[1]);
    return query.get(field)?.split(",").includes(id) ?? false;
  });
  await expect(checkbox).toBeChecked();
}

test("compares selected goal and project tasks with keyboard disclosure in signed-in layouts", async ({
  page,
}) => {
  test.setTimeout(60_000);
  await page.clock.setFixedTime(new Date("2026-03-25T12:00:00Z"));
  const secondGoal = { ...goal, id: "01994860-38b2-7123-8316-78234be12241", title: "Travel" };
  const second = {
    ...project,
    id: "01994860-38b2-7123-8316-78234be12242",
    goalId: secondGoal.id,
    title: "Madrid",
  };
  const first = { ...task, start: "2026-03-25", end: "2026-03-27" };
  const other = {
    ...first,
    id: "01994860-38b2-7123-8316-78234be12243",
    projectId: second.id,
    title: "Reserve a room",
  };
  const child = {
    ...first,
    id: "01994860-38b2-7123-8316-78234be12244",
    parentTaskId: task.id,
    assignees: [],
    title: "Choose a seat",
  };
  const union: { goal: string | null; project: string | null; offset: number }[] = [];
  await page.route("**/web/api/v1/goals?*", (route) => route.fulfill(list([goal, secondGoal])));
  await page.route("**/web/api/v1/projects?*", (route) =>
    route.fulfill(
      list(new URL(route.request().url()).searchParams.has("archived") ? [] : [project, second])
    )
  );
  await page.route("**/web/api/v1/planning/tasks?*", (route) => {
    const query = new URL(route.request().url()).searchParams;
    const goal = query.get("goalIds");
    const project = query.get("projectIds");
    const offset = Number(query.get("offset"));
    union.push({ goal, project, offset });
    const items = [...(goal ? [first, child] : []), ...(project ? [other] : [])];
    return route.fulfill({ json: { items: items.slice(offset, offset + 1), total: items.length } });
  });
  await openPlanning(page, () => page.goto("/#/"));
  await button(page, `Expand ${secondGoal.title}`).click();
  expect(union).toEqual([]);
  await selectComparisonItem(page, `Select goal ${goal.title}`, "goalIds", goal.id);
  await selectComparisonItem(page, `Select project ${second.title}`, "projectIds", second.id);
  const table = page.getByRole("table", { name: "Selected tasks" });
  await expect(table.getByText(other.title)).toBeVisible();
  expect(union.filter((request) => request.project === second.id)).toEqual(
    [0, 1, 2].map((offset) => ({ goal: goal.id, project: second.id, offset }))
  );
  await expect(table.getByRole("link", { name: second.title })).toHaveAttribute(
    "href",
    `#/projects/${second.id}`
  );
  await expect(table.getByText(child.title)).toHaveCount(0);
  const expand = table.getByRole("button", { name: `Expand subtasks for ${task.title}` });
  await expand.focus();
  await page.keyboard.press("Enter");
  await expect(table.getByText(child.title)).toBeVisible();
  await expect(
    table.getByRole("button", { name: `Collapse subtasks for ${task.title}` })
  ).toHaveAttribute("aria-expanded", "true");
  await button(page, "Board").click();
  await expect(page.locator(".board").getByText(child.title)).toBeVisible();
  await button(page, "Roadmap").click();
  await expect(page.locator(".timeline-bar")).toHaveCount(3);
  await expect(page.locator(".timeline").getByText(other.title)).toBeVisible();
  await expect(page).toHaveURL(/goalIds=.*projectIds=.*layout=roadmap/);
  await openPlanning(page, () => page.reload());
  await expect(button(page, "Roadmap")).toHaveAttribute("aria-pressed", "true");
  await expect(page.getByRole("checkbox", { name: "Select project Madrid" })).toBeChecked();
  await expect(page.locator(".timeline-bar")).toHaveCount(2);
  await expect(page.locator(".timeline").getByText(other.title)).toBeVisible();
  expect((await new AxeBuilder({ page }).include(".task-comparison").analyze()).violations).toEqual(
    []
  );
});

test("an aggregate 403 clears task results before rechecking the signed-in account", async ({
  page,
}) => {
  await page.route("**/web/api/v1/planning/tasks?*", (route) => route.fulfill(list([task])));
  await openPlanning(page, () => page.goto(`/#/selection?projectIds=${project.id},${project.id}`));
  await expect(page.getByRole("table").getByText(task.title)).toBeVisible();
  const check = Promise.withResolvers<void>();
  await page.route("**/web/api/auth/me", async (route) => {
    await check.promise;
    await route.fulfill({ json: { data: { ...user, disabled: true } } });
  });
  await page.route("**/web/api/v1/planning/tasks?*", (route) => {
    expect(new URL(route.request().url()).searchParams.get("projectIds")).toBe(project.id);
    return route.fulfill({ status: 403 });
  });
  await button(page, "Refresh").click();
  await expect(page.getByText(task.title)).toHaveCount(0);
  await expect(page.getByRole("checkbox", { name: /Lisbon/ })).toHaveCount(0);
  check.resolve();
  await expect(page.getByText(/account is disabled/)).toBeVisible();
});

test("compares active projects from two goals on a Board and a Roadmap", async ({ page }) => {
  const secondGoal = { ...goal, id: "01994860-38b2-7123-8316-78234be12251", title: "Home" };
  const empty = {
    ...project,
    id: "01994860-38b2-7123-8316-78234be12252",
    goalId: secondGoal.id,
    title: "Empty project",
    start: null,
    end: null,
  };
  const active = {
    ...project,
    status: "inProgress",
    start: new Date().toISOString().slice(0, 10),
  } as const;
  const archive = {
    ...project,
    id: "01994860-38b2-7123-8316-78234be12253",
    title: "Archived project",
    archived: true,
  };
  let taskRequests = 0;
  const edge = {
    createdAt: date,
    updatedAt: date,
    revision: "1",
    id: "01994860-38b2-7123-8316-78234be12254",
    blocker: { kind: "project", id: active.id },
    blocked: { kind: "project", id: empty.id },
  };
  let linked = false;
  await page.route(/\/web\/api\/v1\/dependencies(?:\?|$)/, (route) => {
    const request = route.request();
    expect(request.headers()["x-milestones-owner"]).toBe(user.id);
    if (request.method() === "GET") return route.fulfill(list(linked ? [edge] : []));
    expect(request.method()).toBe("POST");
    expect(request.postDataJSON()).toEqual({
      blocker: { kind: "project", projectId: active.id },
      blocked: { kind: "project", projectId: empty.id },
    });
    linked = true;
    return route.fulfill({ status: 201, json: { data: edge }, headers: { ETag: '"1"' } });
  });
  await page.route(`**/web/api/v1/dependencies/${edge.id}`, (route) => {
    expect(route.request().method()).toBe("DELETE");
    expect(route.request().headers()["if-match"]).toBe('"1"');
    expect(route.request().headers()["x-milestones-owner"]).toBe(user.id);
    linked = false;
    return route.fulfill({ status: 204 });
  });

  await page.route("**/web/api/v1/goals?*", (route) => route.fulfill(list([goal, secondGoal])));
  await page.route("**/web/api/v1/planning/tasks?*", (route) => {
    taskRequests++;
    return route.fulfill(list([]));
  });
  await page.route("**/web/api/v1/projects?*", (route) => {
    const query = new URL(route.request().url()).searchParams;
    return route.fulfill(list(query.has("archived") ? [archive] : [empty, active]));
  });
  await openPlanning(page, () => page.goto("/#/selection"));
  await expect(page.getByText("Tick goals or projects to see them together")).toBeVisible();
  await selectComparisonItem(page, `Select goal ${goal.title}`, "goalIds", goal.id);
  await selectComparisonItem(page, `Select goal ${secondGoal.title}`, "goalIds", secondGoal.id);
  const icebox = page.getByRole("region", { name: "Icebox" });
  const inProgress = page.getByRole("region", { name: "In Progress" });
  await expect(icebox.getByRole("link", { name: "Empty project Home" })).toHaveAttribute(
    "href",
    `#/projects/${empty.id}`
  );
  await expect(inProgress.getByRole("link", { name: `Lisbon ${goal.title}` })).toBeVisible();
  await expect(page.locator(".board").getByText(archive.title)).toHaveCount(0);
  await openPlanning(page, () => page.reload());
  await expect(button(page, "Projects")).toHaveAttribute("aria-pressed", "true");
  await expect(icebox.getByText(empty.title)).toBeVisible();
  await button(page, "Roadmap").click();
  const timeline = page.locator(".timeline");
  await expect(timeline.getByRole("link", { name: active.title })).toBeVisible();
  await expect(timeline.locator(".timeline-bar")).toHaveCount(1);
  await expect(timeline.getByText(goal.title, { exact: true })).toBeVisible();
  await expect(page.locator(".undated").getByRole("link", { name: empty.title })).toBeVisible();
  await page.getByText("Schedule Table", { exact: true }).click();
  const schedule = page.getByRole("table", { name: "Roadmap Schedule" });
  await expect(schedule.getByRole("columnheader", { name: "Project" })).toBeVisible();
  await expect(schedule.getByRole("link", { name: empty.title })).toBeVisible();
  await page.getByText("Project Dependencies", { exact: true }).click();
  await page.getByRole("combobox", { name: "Predecessor", exact: true }).selectOption(active.id);
  await page.getByRole("combobox", { name: "Dependent", exact: true }).selectOption(empty.id);
  await button(page, "Add Dependency").click();
  await expect(
    page.getByText(`${empty.title} depends on ${active.title}`, { exact: false })
  ).toBeVisible();
  expect(linked).toBe(true);
  await button(page, "Remove Dependency").click();
  await expect(button(page, "Remove Dependency")).toHaveCount(0);
  expect(linked).toBe(false);
  expect(taskRequests).toBe(0);
  await button(page, "Tasks").click();
  await expect(button(page, "Tasks")).toHaveAttribute("aria-pressed", "true");
  await expect(
    page.getByRole("checkbox", { name: `Select goal ${secondGoal.title}` })
  ).toBeChecked();
});

test("archives are read-only and a new account never inherits the old project", async ({
  page,
}) => {
  await page.route("**/web/api/v1/projects?*", (route) =>
    route.fulfill(
      list(route.request().url().includes("archived=true") ? [{ ...project, archived: true }] : [])
    )
  );
  await page.goto("/");
  await page.getByLabel("Project status").selectOption("Archived");
  await page
    .getByRole("main")
    .getByRole("link", { name: /Lisbon/ })
    .click();
  await expect(page.getByRole("heading", { name: project.title })).toBeVisible();
  await expect(button(page, "New Task")).toHaveCount(0);
  const next = { ...user, id: "01994860-38b2-7123-8316-78234be12236", displayName: "Robin Li" };
  await page.route("**/web/api/auth/me", (route) => route.fulfill({ json: { data: next } }));
  await page.route("**/web/api/v1/**", (route) => route.fulfill(list([])));
  await unshared(page);
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect(button(page, "Robin Li menu")).toBeVisible();
  await expect(page.getByText("This item could not be found")).toBeVisible();
  await expect(page.getByText(project.title)).toHaveCount(0);
  await expect(page.getByText(goal.title)).toHaveCount(0);
});

const taskPath = `${projectPath}/tasks/${task.id}`;

test("Home pages open tasks across projects and moves back after completing the last row", async ({
  page,
}) => {
  test.setTimeout(60_000);
  const other = {
    ...project,
    id: "01994860-38b2-7123-8316-78234be12236",
    goalId: null,
    title: "Garden",
  };
  const rows: TaskDto[] = Array.from({ length: 20 }, (_, index) => ({
    ...task,
    id: `01994860-38b2-7123-8316-78234be122${index + 40}`,
    projectId: other.id,
    title: `Plant ${index}`,
    status: "inProgress",
    end: "2028-02-01",
  }));
  rows.push(task);
  const offsets: number[] = [];
  await page.route("**/web/api/v1/projects?*", (route) =>
    route.fulfill(list(route.request().url().includes("archived=true") ? [] : [project, other]))
  );
  await page.route(openTasks, (route) => {
    const params = new URL(route.request().url()).searchParams;
    expect(params.get("limit")).toBe("20");
    const offset = Number(params.get("offset"));
    offsets.push(offset);
    return route.fulfill({
      headers: owner,
      json: { items: rows.slice(offset, offset + 20), total: rows.length },
    });
  });
  await page.route(taskPath, (route) => {
    expect(route.request().headers()["if-match"]).toBe('"12"');
    expect(route.request().postDataJSON()).toEqual({ status: "done" });
    rows.pop();
    return route.fulfill({ json: { data: { ...task, status: "done", revision: "13" } } });
  });
  await page.goto("/");
  await page.getByLabel("Tasks Due range").selectOption("All Dates");
  const section = page.getByRole("region", { name: "Tasks Due" });
  await expect(button(page, "Plant 0")).toBeVisible();
  await expect(section.getByRole("link", { name: "Garden" }).first()).toHaveAttribute(
    "href",
    `#/projects/${other.id}`
  );
  await expect(section.getByText("1 Feb").first()).toBeVisible();
  expect((await new AxeBuilder({ page }).include(".home-tasks").analyze()).violations).toEqual([]);
  await page.setViewportSize({ width: 390, height: 844 });
  await button(page, "Next tasks").press("Enter");
  await button(page, task.title).press("Enter");
  await page.getByRole("combobox", { name: "Status", exact: true }).selectOption("done");
  await button(page, "Save Changes").click();
  await expect(button(page, "Plant 0")).toBeVisible();
  await expect(button(page, "Next tasks")).toHaveCount(0);
  await expect(button(page, task.title)).toHaveCount(0);
  expect(offsets).toEqual([0, 0, 20, 20, 0]);
  await section.getByRole("link", { name: "Garden" }).first().click();
  await expect(page).toHaveURL(new RegExp(`#/projects/${other.id}`));
  await expect(section).toHaveCount(0);
});

test("Home refreshes a moved task by ID and keeps the draft for explicit review", async ({
  page,
}) => {
  const writes: string[] = [];
  const latest = { ...task, title: "New server title", revision: "19" };
  await page.route(openTasks, (route) =>
    route.fulfill({ headers: owner, ...list(writes.length ? [] : [task]) })
  );
  await page.route(taskPath, (route) => {
    const request = route.request();
    if (request.method() === "GET")
      return route.fulfill({ headers: { ETag: '"19"' }, json: { data: latest } });
    writes.push(request.headers()["if-match"]);
    expect(request.postDataJSON()).toEqual({ title: "Draft title" });
    return route.fulfill(
      writes.length === 1
        ? { status: 412 }
        : { json: { data: { ...latest, title: "Draft title", revision: "20" } } }
    );
  });
  await page.goto("/");
  await page.getByLabel("Tasks Due range").selectOption("All Dates");
  await button(page, task.title).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Task title").fill("Draft title");
  await button(page, "Save Changes").click();
  await dialog.getByRole("button", { name: "Refresh" }).click();
  await expect(dialog.getByRole("status")).toContainText(latest.title);
  await expect(dialog.getByLabel("Task title")).toHaveValue("Draft title");
  expect(writes).toEqual(['"12"']);
  await button(page, "Save Changes").click();
  await expect(dialog).toHaveCount(0);
  expect(writes).toEqual(['"12"', '"19"']);
});

test("Home isolates a task list failure and discards a late retry after session denial", async ({
  page,
}) => {
  const release = Promise.withResolvers<void>();
  await page.route(openTasks, async (route) => {
    await release.promise;
    await route.fulfill({ status: 503 });
  });
  try {
    await openPlanning(page, () => page.goto("/"));
    await expect(button(page, "Add Goal")).toBeEnabled();
    await expect(page.getByText("Loading tasks…")).toBeVisible();
  } finally {
    release.resolve();
  }
  await expect(page.getByText("Couldn’t load tasks.", { exact: false })).toBeVisible();
  const retryStarted = Promise.withResolvers<void>();
  const releaseRetry = Promise.withResolvers<void>();
  const retryFinished = Promise.withResolvers<void>();
  await page.route(openTasks, async (route) => {
    retryStarted.resolve();
    await releaseRetry.promise;
    try {
      await route.fulfill({ headers: owner, ...list([task]) });
    } finally {
      retryFinished.resolve();
    }
  });
  try {
    await button(page, "Retry").click();
    await retryStarted.promise;
    await page.route("**/web/api/auth/me", (route) => route.fulfill({ status: 403 }));
    await page.evaluate(() => window.dispatchEvent(new Event("focus")));
    await expect(page.getByRole("alert")).toContainText("sign-in service");
    releaseRetry.resolve();
    await retryFinished.promise;
    await expect(page.getByRole("alert")).toContainText("sign-in service");
    await expect(page.getByText(goal.title)).toHaveCount(0);
    await expect(button(page, task.title)).toHaveCount(0);
  } finally {
    releaseRetry.resolve();
  }
});

test("Home keeps an offline draft locked if the project is archived on reconnect", async ({
  page,
}) => {
  await page.route(openTasks, (route) => route.fulfill({ headers: owner, ...list([task]) }));
  let writes = 0;
  await page.route(taskPath, (route) => {
    writes++;
    return route.fulfill({ status: 412 });
  });
  await page.goto("/");
  await page.getByLabel("Tasks Due range").selectOption("All Dates");
  await button(page, task.title).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Task title").fill("Unsaved");
  await page.evaluate(() => window.dispatchEvent(new Event("offline")));
  await expect(dialog.getByText(/^Offline/)).toBeVisible();
  await expect(button(page, "Save Changes")).toBeDisabled();
  await page.route("**/web/api/v1/projects?*", (route) =>
    route.fulfill(
      list(route.request().url().includes("archived=true") ? [{ ...project, archived: true }] : [])
    )
  );
  await page.evaluate(() => window.dispatchEvent(new Event("online")));
  await expect(page.getByText("No open tasks")).toHaveCount(1);
  await expect(dialog.getByLabel("Task title")).toHaveValue("Unsaved");
  await expect(button(page, "Save Changes")).toBeDisabled();
  await dialog.locator("form").evaluate((form: HTMLFormElement) => form.requestSubmit());
  expect(writes).toBe(0);
});

test("edits a task by keyboard, reloads completion and clears dates on a phone", async ({
  page,
}) => {
  test.setTimeout(90_000);
  let current = task;
  const writes: object[] = [];
  await page.route(viewTasksPath, (route) => route.fulfill(taskList([current])));
  await page.route(taskPath, (route) => {
    const request = route.request();
    expect(request.method()).toBe("PATCH");
    expect(request.headers()["if-match"]).toEqual(`"${current.revision}"`);
    expect(request.headers()["x-milestones-csrf"]).toBeUndefined();
    writes.push(request.postDataJSON());
    current = { ...current, ...request.postDataJSON(), revision: "9007199254740993" };
    return route.fulfill({ json: { data: current } });
  });
  await page.goto(view);
  const opener = button(page, task.title);
  await opener.focus();
  await page.keyboard.press("Enter");
  const dialog = page.getByRole("dialog", { name: "Task Details" });
  const title = dialog.getByLabel("Task title");
  await title.fill("h?");
  await title.press("h");
  await title.press("Shift+?");
  await expect(page).toHaveURL(new RegExp(`${view}$`));
  await page.keyboard.press("Escape");
  await expect(opener).toBeFocused();
  await opener.click();
  await expect(title).toHaveValue(task.title);
  expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
  const save = button(page, "Save Changes");
  await expect(save).toBeDisabled();
  await title.fill("   ");
  await save.click();
  await expect(dialog.getByRole("alert")).toContainText("title");
  await title.fill("  Check tickets  ");
  await dialog.getByLabel("Status").selectOption("done");
  await dialog.getByLabel("Priority").selectOption("urgent");
  await dialog.getByLabel("Start").fill("2026-06-04");
  await dialog.getByLabel("Due").fill("2026-06-03");
  await save.click();
  await expect(dialog.getByRole("alert")).toContainText("Due date");
  expect(writes).toEqual([]);
  await dialog.getByLabel("Due").fill("2026-06-05");
  await save.click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByRole("progressbar", { name: "1 of 1 complete" })).toBeVisible();
  await expect(page.getByText("5 Jun")).toBeVisible();
  expect(writes).toEqual([
    {
      title: "Check tickets",
      status: "done",
      priority: "urgent",
      start: "2026-06-04",
      end: "2026-06-05",
    },
  ]);
  await page.setViewportSize({ width: 390, height: 844 });
  await page.reload();
  await button(page, "Check tickets").click();
  await expect(dialog.getByLabel("Priority")).toHaveValue("urgent");
  await expect(dialog.getByLabel("Start")).toHaveValue("2026-06-04");
  await expect(dialog.getByLabel("Due")).toHaveValue("2026-06-05");
  const sheet = await dialog.boundingBox();
  expect(sheet?.width).toBe(390);
  expect((sheet?.y ?? 0) + (sheet?.height ?? 0)).toBe(844);
  expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
  await dialog.getByLabel("Start").fill("");
  await dialog.getByLabel("Due").fill("");
  await save.click();
  await expect(page.getByText("—")).toBeVisible();
  expect(writes[1]).toEqual({ start: null, end: null });
});

test("keeps only local edits across a conflict, failed refresh and explicit review", async ({
  page,
}) => {
  let current = task;
  let unavailable = false;
  const writes: object[] = [];
  await page.route(viewTasksPath, (route) =>
    route.fulfill(unavailable ? { status: 503 } : taskList([current]))
  );
  await page.route(taskPath, (route) => {
    const request = route.request();
    writes.push({ revision: request.headers()["if-match"], patch: request.postDataJSON() });
    if (writes.length === 1) {
      current = {
        ...task,
        revision: "19",
        title: "Buy tickets",
        priority: "urgent",
        status: "inProgress",
        start: "2026-06-01",
      };
      return route.fulfill({ status: 412 });
    }
    current = { ...current, ...request.postDataJSON(), revision: "20" };
    return route.fulfill({ json: { data: current } });
  });
  await page.goto(view);
  await button(page, task.title).click();
  const dialog = page.getByRole("dialog");
  const title = dialog.getByLabel("Task title");
  await title.fill("Check tickets");
  await dialog.getByLabel("Due").fill("2026-06-02");
  await button(page, "Save Changes").click();
  await expect(dialog.getByRole("alert")).toContainText("task changed");
  await expect(title).toHaveValue("Check tickets");
  unavailable = true;
  const refresh = dialog.getByRole("button", { name: "Refresh", exact: true });
  await refresh.click();
  await expect(dialog.getByRole("alert")).toContainText("Couldn’t refresh");
  await expect(title).toHaveValue("Check tickets");
  unavailable = false;
  await refresh.click();
  await expect(dialog.getByRole("status")).toContainText("Buy tickets");
  await expect(title).toHaveValue("Check tickets");
  await expect(dialog.getByLabel("Due")).toHaveValue("2026-06-02");
  await expect(dialog.getByLabel("Start")).toHaveValue("2026-06-01");
  await expect(dialog.getByLabel("Priority")).toHaveValue("urgent");
  await expect(dialog.getByLabel("Status")).toHaveValue("inProgress");
  const patch = { title: "Check tickets", end: "2026-06-02" };
  expect(writes).toEqual([{ revision: '"12"', patch }]);
  await button(page, "Save Changes").click();
  await expect(button(page, "Check tickets")).toBeVisible();
  expect(writes).toEqual([
    { revision: '"12"', patch },
    { revision: '"19"', patch },
  ]);
});

test("an archived project stays read-only after refreshing a stale task", async ({ page }) => {
  await page.route(viewTasksPath, (route) => route.fulfill(taskList([task])));
  await page.route(taskPath, (route) => route.fulfill({ status: 412 }));
  await page.goto(view);
  await button(page, task.title).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Status").selectOption("done");
  await button(page, "Save Changes").click();
  await page.route("**/web/api/v1/projects?*", (route) =>
    route.fulfill(
      list(route.request().url().includes("archived=true") ? [{ ...project, archived: true }] : [])
    )
  );
  await dialog.getByRole("button", { name: "Refresh" }).click();
  await expect(dialog.getByRole("alert")).toContainText("no longer available");
  await expect(dialog.getByLabel("Status")).toHaveValue("done");
  await expect(button(page, "Save Changes")).toBeDisabled();
  await button(page, "Cancel").click();
  await expect(page.getByText(task.title)).toBeVisible();
  await expect(button(page, task.title)).toHaveCount(0);
  await expect(button(page, "New Task")).toHaveCount(0);
});

test("a rejected write drops the draft before rechecking the account", async ({ page }) => {
  let writes = 0;
  await page.route(viewTasksPath, (route) => route.fulfill(taskList([task])));
  await page.route(taskPath, (route) => {
    if (route.request().method() === "GET")
      return route.fulfill({ json: { data: task }, headers: { ETag: `"${task.revision}"` } });
    expect(route.request().method()).toBe("PATCH");
    writes++;
    return route.fulfill({ status: 403 });
  });
  await openPlanning(page, () => page.goto(view));
  await button(page, task.title).click();
  await page.getByLabel("Task title").fill("Private draft");
  const check = Promise.withResolvers<void>();
  await page.route("**/web/api/auth/me", async (route) => {
    await check.promise;
    await route.fulfill({ json: { data: user } });
  });
  await button(page, "Save Changes").click();
  await expect(page.getByText("Checking your session…")).toBeVisible();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(page.getByText(task.title)).toHaveCount(0);
  check.resolve();
  await expect(page.getByRole("alert")).toContainText("Couldn’t load your workspace.");
  await expect(page.getByText(task.title)).toHaveCount(0);
  await button(page, "Try Again").click();
  await expect(button(page, task.title)).toBeVisible();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  expect(writes).toBe(1);
  expect(await page.evaluate(() => [localStorage.length, sessionStorage.length])).toEqual([0, 0]);
});

test("an unconfirmed save waits for refresh before showing the saved result", async ({ page }) => {
  let current = task;
  let writes = 0;
  const release = Promise.withResolvers<void>();
  await page.route(viewTasksPath, (route) => route.fulfill(taskList([current])));
  await page.route(taskPath, async (route) => {
    writes++;
    await release.promise;
    current = { ...task, priority: "high", revision: "13" };
    await route.abort();
  });
  await page.goto(view);
  await button(page, task.title).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Priority").selectOption("high");
  await button(page, "Save Changes").click();
  await expect(button(page, "Saving…")).toBeDisabled();
  await page.keyboard.press("Escape");
  await expect(dialog).toBeVisible();
  release.resolve();
  await expect(dialog.getByRole("alert")).toContainText("Couldn’t confirm");
  await dialog.getByRole("button", { name: "Refresh" }).click();
  await expect(dialog.getByRole("status")).toContainText("already saved");
  await expect(button(page, "Save Changes")).toBeDisabled();
  expect(writes).toBe(1);
});

test("rejects tasks outside the selected project and subtasks in a project response", async ({
  page,
}) => {
  const other = "01994860-38b2-7123-8316-78234be12234";
  await page.route(viewTasksPath, (route) =>
    route.fulfill(taskList([{ ...task, projectId: other }]))
  );
  await openPlanning(page, () => page.goto(view));
  await expect(page.getByRole("alert")).toContainText("Couldn’t load");
  await expect(page.getByText(task.title)).toHaveCount(0);
  await page.route(viewTasksPath, (route) =>
    route.fulfill(taskList([{ ...task, parentTaskId: other }]))
  );
  await button(page, "Try Again").click();
  await expect(page.getByRole("alert")).toContainText("Couldn’t load");
  await expect(page.getByText(task.title)).toHaveCount(0);
});

const roadmap = `/#/projects/${project.id}/views/${viewIds.roadmap}`;
const scheduled = { ...task, start: "2026-12-14", end: "2026-12-19" };

async function schedule(
  page: Page,
  initial: TaskDto = scheduled,
  custom?: Pick<TaskDto, "start" | "end">
) {
  await page.clock.setFixedTime(new Date("2026-12-14T12:00:00Z"));
  const server = {
    task: { ...initial },
    additional: [] as RoadmapTaskDto[],
    custom,
    viewRevision: "1",
    writes: [] as object[],
  };
  const savedViews = projectViews(project.id);
  const selected = savedViews.find((view) => view.id === viewIds.roadmap);
  if (!selected) throw new Error("Expected a Roadmap fixture");
  if (custom) {
    selected.roadmapStartFieldId = "01994860-38b2-7123-8316-78234be12271";
    selected.roadmapEndFieldId = "01994860-38b2-7123-8316-78234be12272";
  }
  const viewHeader = () => ({ "X-View-Revision": server.viewRevision });
  await page.route(`${projectPath}/views?*`, (route) =>
    route.fulfill(
      list(
        savedViews.map((view) =>
          view.id === viewIds.roadmap ? { ...view, revision: server.viewRevision } : view
        )
      )
    )
  );
  await page.route(viewTasksPath, (route) => route.fulfill(taskList([server.task])));
  const path = `${projectPath}/views/${viewIds.roadmap}`;
  await page.route(`${path}/roadmap-tasks?*`, (route) => {
    const { start, end } = server.custom ?? server.task;
    return route.fulfill({
      ...list([{ task: server.task, start, end }, ...server.additional]),
      headers: viewHeader(),
    });
  });
  await page.route(`${path}/tasks/${initial.id}/dates`, (route) => {
    const request = route.request();
    expect(request.method()).toBe("PUT");
    const body = request.postDataJSON();
    const revision = request.headers()["if-match"];
    server.writes.push({ revision, body });
    if (revision !== `"${server.viewRevision}"` || body.taskRevision !== server.task.revision)
      return route.fulfill({ status: 412 });
    const { start, end } = body;
    const taskRevision = String(Number(server.task.revision) + 1);
    if (server.custom) server.custom = { start, end };
    else server.task = { ...server.task, start, end };
    server.task.revision = taskRevision;
    return route.fulfill({ headers: viewHeader(), json: { data: { taskRevision, start, end } } });
  });
  return server;
}

async function bounds(locator: Locator) {
  const box = await locator.boundingBox();
  if (!box) throw new Error("Expected a visible Roadmap control");
  return { x: box.x + box.width / 2, y: box.y + box.height / 2, width: box.width };
}

async function dragBar(page: Page, control: Locator, days: number) {
  const { x, y } = await bounds(control);
  const day = (await bounds(page.locator(".timeline-track"))).width / 42;
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x + days * day, y, { steps: 8 });
}

test("Roadmap bars show the task’s current status", async ({ page }) => {
  const server = await schedule(page, { ...scheduled, status: "inProgress" });
  await openPlanning(page, () => page.goto(roadmap));
  const bar = page.locator(".timeline-bar");
  const open = bar.getByRole("button", { name: /^Open / });
  const key = page.getByRole("region", { name: "Roadmap task statuses" });
  await expect(key.getByText("In Progress", { exact: true })).toBeVisible();
  await expect(bar).toHaveAttribute("data-status", "In Progress");
  await expect(open).toHaveAccessibleDescription("In Progress");

  server.task.status = "done";
  await openPlanning(page, () => page.reload());
  await expect(bar).toHaveAttribute("data-status", "Done");
  await expect(open).toHaveAccessibleDescription("Done");
});

test("prints the active Roadmap timeline without editing controls", async ({ page }) => {
  await schedule(page);
  await page.addInitScript(() => {
    window.print = () => {
      document.documentElement.dataset.printRequested = "true";
    };
  });
  await page.goto(roadmap);
  await button(page, "Month").click();
  const print = button(page, "Print / Save as PDF");
  await print.click();
  await expect(page.locator("html")).toHaveAttribute("data-print-requested", "true");

  const dateLabels = page.locator(".timeline-dates span");
  const monthLabels = await dateLabels.allTextContents();
  await page.getByText("Schedule Table", { exact: true }).press("Enter");
  const scheduleTable = page.getByRole("table", { name: "Roadmap Schedule" });
  await expect(scheduleTable).toBeVisible();
  await page.emulateMedia({ media: "print" });
  await expect(page.getByRole("heading", { name: project.title })).toBeVisible();
  await expect(page.getByRole("heading", { name: "Roadmap" })).toBeVisible();
  await expect(button(page, task.title)).toBeVisible();
  await expect(page.locator(".timeline-bar")).toBeVisible();
  await expect(dateLabels).toHaveText(monthLabels);
  await expect(page.getByRole("navigation", { name: "Views" })).toBeHidden();
  await expect(print).toBeHidden();
  await expect(scheduleTable).toBeHidden();
  await expect(button(page, `Edit predecessors for ${task.title}`)).toBeHidden();
  await expect(button(page, `Change due date for ${task.title}`)).toBeHidden();

  await page.emulateMedia({ media: "screen" });
  await expect(print).toBeVisible();
  await expect(scheduleTable).toBeVisible();
  await expect(page.getByRole("heading", { name: "Roadmap" })).toBeHidden();
});

test("moves a Roadmap point by keyboard and lists effective dates and undated tasks in the schedule table", async ({
  page,
}) => {
  test.setTimeout(60_000);
  const server = await schedule(page, { ...scheduled, start: null });
  const undated = { ...task, id: "01994860-38b2-7123-8316-78234be12276", title: "Pack Bags" };
  const later = {
    ...task,
    id: "01994860-38b2-7123-8316-78234be12277",
    title: "Renew Pass",
    start: "2027-10-12",
  };
  server.additional = [
    { task: undated, start: null, end: null },
    { task: later, start: later.start, end: null },
  ];
  await page.route(`${projectPath}/task-dependencies?*`, (route) =>
    route.fulfill(
      list([
        {
          id: "01994860-38b2-7123-8316-78234be12278",
          revision: "1",
          createdAt: date,
          updatedAt: date,
          blocker: { kind: "task", id: later.id },
          blocked: { kind: "task", id: task.id },
        },
      ])
    )
  );
  await openPlanning(page, () => page.goto(roadmap));
  const point = page.locator(`[data-timeline-task="${task.id}"]`);
  const move = point.getByRole("button", {
    name: `Open ${task.title}, due 19 Dec, depends on Renew Pass`,
  });
  await expect(point).toHaveAttribute("data-point", "true");
  await move.press("ArrowRight");
  await expect(point.getByRole("button", { name: /due 20 Dec/ })).toBeFocused();
  expect(server.writes).toEqual([
    { revision: '"1"', body: { taskRevision: "12", start: null, end: "2026-12-20" } },
  ]);
  await expect(page.locator(`[data-timeline-task="${later.id}"]`)).toHaveCount(0);

  await page.getByText("Schedule Table", { exact: true }).press("Enter");
  const table = page.getByRole("table", { name: "Roadmap Schedule" });
  const currentRow = table.getByRole("row", { name: /^Book train/ });
  await expect(currentRow.locator("time")).toHaveAttribute("datetime", "2026-12-20");
  await expect(currentRow.getByRole("cell", { name: "Todo", exact: true })).toBeVisible();
  await expect(currentRow.getByRole("cell", { name: later.title, exact: true })).toBeVisible();
  const laterRow = table.getByRole("row", { name: /^Renew Pass/ });
  await expect(laterRow.locator("time")).toHaveText("12 Oct 2027");
  const undatedRow = table.getByRole("row", { name: /^Pack Bags/ });
  await expect(undatedRow.getByRole("cell", { name: "No date", exact: true })).toHaveCount(2);
  const audit = await new AxeBuilder({ page }).include(".roadmap-schedule").analyze();
  expect(audit.violations).toEqual([]);
  await undatedRow.getByRole("button", { name: "Edit dates for Pack Bags" }).press("Enter");
  const dialog = page.getByRole("dialog", { name: "Roadmap Dates" });
  await expect(dialog.getByLabel("Start")).toHaveValue("");
  await expect(dialog.getByLabel("Due")).toHaveValue("");
});

test("shows Roadmap project dates and falls back to the scheduled task span", async ({ page }) => {
  await schedule(page);
  await openPlanning(page, () => page.goto(roadmap));
  await expect(page.getByRole("img", { name: "Project schedule, 14 Dec to 19 Dec" })).toBeVisible();
  await expect(page.getByRole("img", { name: /^Project end,/ })).toHaveCount(0);

  const datedProject = { ...project, start: "2026-12-09", end: "2026-12-23" };
  await page.route("**/web/api/v1/projects?*", (route) =>
    route.fulfill(list(route.request().url().includes("archived=true") ? [] : [datedProject]))
  );
  await openPlanning(page, () => page.reload());
  await expect(page.getByRole("img", { name: "Project schedule, 9 Dec to 23 Dec" })).toBeVisible();
  await expect(page.getByRole("img", { name: "Project end, 23 Dec" })).toBeVisible();
  await expect(
    page.getByRole("button", { name: /^Open Book train, 14 Dec to 19 Dec/ })
  ).toBeVisible();
});

test("the authenticated Roadmap saves moves and both edges and reloads the table", async ({
  page,
}) => {
  test.setTimeout(90_000);
  const server = await schedule(page);
  await openPlanning(page, () => page.goto(view));
  await page.getByRole("link", { name: "Roadmap" }).click();
  await expect(page).toHaveURL(new RegExp(`${roadmap}$`));
  const bar = page.getByRole("button", { name: /^Open Book train/ });
  await expect(bar).toHaveAccessibleName(/14 Dec to 19 Dec/);
  expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
  await dragBar(page, bar, 2);
  await page.keyboard.press("Escape");
  await page.mouse.up();
  await expect(bar).toHaveAccessibleName(/14 Dec to 19 Dec/);
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await dragBar(page, bar, 2);
  await bar.dispatchEvent("pointercancel", { pointerId: 1 });
  await page.mouse.up();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await dragBar(page, bar, 0);
  await page.mouse.move((await bounds(bar)).x, (await bounds(bar)).y + 10);
  await page.mouse.up();
  expect(server.writes).toEqual([]);
  await dragBar(page, bar, 3);
  await page.mouse.up();
  await expect(bar).toHaveAccessibleName(/17 Dec to 22 Dec/);
  const due = button(page, "Change due date for Book train");
  await dragBar(page, due, -2);
  await page.mouse.up();
  await expect(bar).toHaveAccessibleName(/17 Dec to 20 Dec/);
  const start = button(page, "Change start date for Book train");
  await start.press("ArrowLeft");
  await expect(bar).toHaveAccessibleName(/16 Dec to 20 Dec/);
  await expect(start).toBeFocused();
  await bar.press("Shift+ArrowRight");
  await expect(bar).toHaveAccessibleName(/23 Dec to 27 Dec/);
  expect(server.writes).toEqual([
    { revision: '"1"', body: { taskRevision: "12", start: "2026-12-17", end: "2026-12-22" } },
    { revision: '"1"', body: { taskRevision: "13", start: "2026-12-17", end: "2026-12-20" } },
    { revision: '"1"', body: { taskRevision: "14", start: "2026-12-16", end: "2026-12-20" } },
    { revision: '"1"', body: { taskRevision: "15", start: "2026-12-23", end: "2026-12-27" } },
  ]);
  await openPlanning(page, () => page.reload());
  await expect(bar).toHaveAccessibleName(/23 Dec to 27 Dec/);
  await page.getByRole("link", { name: "Table" }).click();
  await expect(page.getByText("27 Dec")).toBeVisible();
  await button(page, task.title).click();
  await expect(page.getByLabel("Start")).toHaveValue("2026-12-23");
});

test("draws visible project dependencies and warns using effective Roadmap dates", async ({
  page,
}) => {
  test.setTimeout(60_000);
  await schedule(page);
  const blocker = {
    ...scheduled,
    id: "01994860-38b2-7123-8316-78234be12273",
    title: "Prepare travel",
    status: "done" as const,
    start: "2026-12-10",
    end: "2026-12-13",
  };
  const blocked = { ...scheduled, start: "2026-12-21", end: "2026-12-24" };
  const edge = (id: string, prerequisite: string) => ({
    id,
    revision: "1",
    createdAt: date,
    updatedAt: date,
    blocker: { kind: "task", id: prerequisite },
    blocked: { kind: "task", id: blocked.id },
  });
  const edges = [
    edge("01994860-38b2-7123-8316-78234be12275", blocker.id),
    edge("01994860-38b2-7123-8316-78234be12276", "01994860-38b2-7123-8316-78234be12274"),
  ];
  const offsets: number[] = [];
  const release = Promise.withResolvers<void>();
  let start: string | null = "2026-12-16";
  let end = "2026-12-23";
  let blockerEnd: string | null = "2026-12-18";
  await page.route(`${projectPath}/views/${viewIds.roadmap}/roadmap-tasks?*`, async (route) => {
    const filtered = new URL(route.request().url()).searchParams.get("filter");
    const rows: RoadmapTaskDto[] = [{ task: blocked, start, end }];
    if (filtered) await release.promise;
    else rows.unshift({ task: blocker, start: "2026-12-17", end: blockerEnd });
    return route.fulfill({ ...list(rows), headers: viewRevision });
  });
  await page.route(`${projectPath}/task-dependencies?*`, (route) => {
    const query = new URL(route.request().url()).searchParams;
    expect(query.get("limit")).toBe("100");
    const offset = Number(query.get("offset"));
    offsets.push(offset);
    return route.fulfill({ json: { items: edges.slice(offset, offset + 1), total: edges.length } });
  });
  await openPlanning(page, () => page.goto(roadmap));
  const warning = page.getByText("1 dependency conflict", { exact: true });
  const arrows = page.locator(".timeline-links path[marker-end]");
  const bar = page.getByRole("button", { name: /^Open Book train/ });
  await expect(warning).toBeVisible();
  await expect(arrows).toHaveCount(1);
  await expect(bar).toHaveAccessibleName(/depends on Prepare travel/);
  expect(offsets).toEqual([0, 1]);

  start = null;
  end = "2026-12-16";
  await button(page, "Refresh").click();
  await expect(bar).toHaveAccessibleName(/due 16 Dec, depends on Prepare travel/);
  await expect(warning).toHaveCount(0);
  await expect(arrows).toHaveCount(1);
  const targetMarker = page.locator(`[data-timeline-task="${blocked.id}"][data-point]`);
  const target = await arrows.evaluate(
    (path: SVGPathElement) => path.getPointAtLength(path.getTotalLength()).x
  );
  const targetCenter = await targetMarker.evaluate((marker) =>
    Number.parseFloat(marker.style.left)
  );
  expect(target).toBeCloseTo(targetCenter * 10);

  const exporting = page.waitForEvent("download");
  await button(page, "Download PNG").click();
  const download = await exporting;
  expect(download.suggestedFilename()).toBe("milestones-roadmap.png");
  const png = await readFile(await download.path());
  expect(png.subarray(0, 8).toString("hex")).toBe("89504e470d0a1a0a");
  expect(png.readUInt32BE(16)).toBeGreaterThan(300);
  expect(png.readUInt32BE(20)).toBeGreaterThan(100);

  const group = page.getByRole("combobox", { name: "Group Roadmap By" });
  await openDisplay(page);
  await group.selectOption("Status");
  await expect(page.locator(".timeline-group-heading h3")).toHaveText(["Todo", "Done"]);
  const sourceBar = page.locator(`[data-timeline-task="${blocker.id}"]`);
  const [sourceY, targetY] = await arrows.evaluate((path: SVGPathElement) => {
    const matrix = path.getScreenCTM();
    if (!matrix) throw new Error("Missing Roadmap connector transform");
    return [0, path.getTotalLength()].map(
      (length) => path.getPointAtLength(length).matrixTransform(matrix).y
    );
  });
  const [sourceBounds, targetBounds] = await Promise.all([
    sourceBar.boundingBox(),
    targetMarker.boundingBox(),
  ]);
  if (!sourceBounds || !targetBounds) throw new Error("Missing Roadmap bars");
  expect(Math.abs(sourceY - (sourceBounds.y + sourceBounds.height / 2))).toBeLessThan(1);
  expect(Math.abs(targetY - (targetBounds.y + targetBounds.height / 2))).toBeLessThan(1);
  await openDisplay(page);
  await group.selectOption("Priority");
  await expect(page.locator(".timeline-group-heading")).toHaveCount(1);
  await openDisplay(page);
  await group.selectOption("");
  await expect(page.locator(".timeline-group-heading")).toHaveCount(0);

  start = "2026-12-16";
  end = "2026-12-23";
  blockerEnd = null;
  await button(page, "Refresh").click();
  await expect(page.getByRole("button", { name: /^Open Prepare travel/ })).toHaveAccessibleName(
    /starts 17 Dec/
  );
  await expect(warning).toHaveCount(0);
  await expect(arrows).toHaveCount(1);
  const sourceMarker = page.locator(`[data-timeline-task="${blocker.id}"][data-point]`);
  const source = await arrows.evaluate((path: SVGPathElement) => path.getPointAtLength(0).x);
  const sourceCenter = await sourceMarker.evaluate((marker) =>
    Number.parseFloat(marker.style.left)
  );
  expect(source).toBeCloseTo(sourceCenter * 10);

  start = "2026-12-18";
  blockerEnd = "2026-12-18";
  await button(page, "Refresh").click();
  await expect(bar).toHaveAccessibleName(/18 Dec to 23 Dec, depends on Prepare travel/);
  await expect(warning).toHaveCount(0);
  await expect(arrows).toHaveCount(1);

  const filter = page.getByRole("combobox", { name: "Filter tasks" });
  await filter.fill("status:todo");
  try {
    await button(page, "Apply").click();
    await expect(page).toHaveURL(/filter=status%3Atodo/);
    await expect(arrows).toHaveCount(0);
  } finally {
    release.resolve();
  }
  await expect(bar).toHaveAccessibleName(/18 Dec to 23 Dec$/);
  await expect(arrows).toHaveCount(0);
  await expect(warning).toHaveCount(0);
  expect(offsets).toEqual([0, 1, 0, 1, 0, 1, 0, 1]);
});

test("edits predecessors from the Roadmap and refreshes the arrows", async ({ page }) => {
  await schedule(page);
  const predecessor = {
    ...scheduled,
    id: "01994860-38b2-7123-8316-78234be12273",
    title: "Prepare Travel",
    start: "2026-12-10",
    end: "2026-12-15",
  };
  const edge = {
    id: "01994860-38b2-7123-8316-78234be12275",
    revision: "1",
    createdAt: date,
    updatedAt: date,
    blocker: { kind: "task", id: predecessor.id },
    blocked: { kind: "task", id: scheduled.id },
  };
  let added = false;
  let reject = true;
  let attempts = 0;
  await page.route(`${projectPath}/views/${viewIds.roadmap}/roadmap-tasks?*`, (route) =>
    route.fulfill({
      ...list([predecessor, scheduled].map((task) => ({ task, start: task.start, end: task.end }))),
      headers: viewRevision,
    })
  );
  await page.route(`${projectPath}/tasks?*`, (route) =>
    route.fulfill(list([predecessor, scheduled]))
  );
  await page.route(`${projectPath}/task-dependencies?*`, (route) =>
    route.fulfill(list(added ? [edge] : []))
  );
  await page.route("**/web/api/v1/dependencies", (route) => {
    attempts++;
    const request = route.request();
    expect(request.method()).toBe("POST");
    expect(request.headers()["x-milestones-csrf"]).toBeUndefined();
    expect(request.postDataJSON()).toEqual({
      blocker: { kind: "task", projectId: project.id, taskId: predecessor.id },
      blocked: { kind: "task", projectId: project.id, taskId: scheduled.id },
    });
    if (reject) return route.fulfill({ status: 400 });
    added = true;
    return route.fulfill({ status: 201, headers: { ETag: '"1"' }, json: { data: edge } });
  });
  await page.route(`**/web/api/v1/dependencies/${edge.id}`, (route) => {
    const request = route.request();
    expect(request.method()).toBe("DELETE");
    expect(request.headers()["if-match"]).toBe('"1"');
    expect(request.headers()["x-milestones-csrf"]).toBeUndefined();
    added = false;
    return route.fulfill({ status: 204 });
  });
  await page.goto(roadmap);
  const bar = page.getByRole("button", { name: /^Open Book train/ });
  const arrows = page.locator(".timeline-links path[marker-end]");
  const handle = button(page, `Edit predecessors for ${scheduled.title}`);
  await handle.press("Enter");
  const picker = page.getByRole("dialog", { name: `Predecessors for ${scheduled.title}` });
  await picker
    .getByRole("combobox", { name: "Predecessor", exact: true })
    .selectOption(predecessor.id);
  const add = picker.getByRole("button", { name: "Add Dependency" });
  await add.click();
  await expect(picker.getByRole("alert")).toContainText("duplicate or a cycle");
  await expect(arrows).toHaveCount(0);
  await picker.getByRole("button", { name: `Close Predecessors for ${scheduled.title}` }).click();

  const source = await bounds(handle);
  const target = await bounds(page.getByRole("button", { name: /^Open Prepare Travel/ }));
  await page.mouse.move(source.x, source.y);
  await page.mouse.down();
  await page.mouse.move(target.x, target.y, { steps: 8 });
  await expect(page.locator("[data-dependency-target=true]")).toHaveCount(1);
  await page.mouse.up();
  await expect(picker.getByRole("combobox", { name: "Predecessor", exact: true })).toHaveValue(
    predecessor.id
  );
  expect(attempts).toBe(1);
  reject = false;
  await add.click();
  await expect(picker.getByRole("list", { name: "Predecessors" })).toContainText(predecessor.title);
  await expect(arrows).toHaveCount(1);

  await picker.getByRole("button", { name: `Close Predecessors for ${scheduled.title}` }).click();
  await bar.click();
  const details = page.getByRole("dialog", { name: "Task Details" });
  await details.getByText("Dependencies", { exact: true }).click();
  await details.getByRole("button", { name: `Remove dependency on ${predecessor.title}` }).click();
  await expect(details.getByText("No predecessors.")).toBeVisible();
  await expect(arrows).toHaveCount(0);
});

test("dropping undated work schedules only the due date and preserves single-date tasks", async ({
  page,
}) => {
  const server = await schedule(page, task);
  await page.goto(roadmap);
  const source = await bounds(button(page, "Schedule Book train"));
  const track = await bounds(page.locator(".timeline-track"));
  await page.mouse.move(source.x, source.y);
  await page.mouse.down();
  await page.mouse.move(track.x - (2.5 * track.width) / 42, track.y, { steps: 8 });
  await page.mouse.up();
  const bar = page.getByRole("button", { name: /^Open Book train/ });
  await expect(bar).toHaveAccessibleName(/18 Dec/);
  await bar.press("ArrowLeft");
  await expect(bar).toHaveAccessibleName(/17 Dec/);
  await button(page, "Change due date for Book train").press("ArrowLeft");
  await expect(bar).toHaveAccessibleName(/16 Dec/);
  expect(server.writes).toEqual([
    { revision: '"1"', body: { taskRevision: "12", start: null, end: "2026-12-18" } },
    { revision: '"1"', body: { taskRevision: "13", start: null, end: "2026-12-17" } },
    { revision: '"1"', body: { taskRevision: "14", start: null, end: "2026-12-16" } },
  ]);
  await bar.click();
  await expect(page.getByRole("dialog").getByLabel("Start")).toHaveValue("");
});

test("reads and edits effective custom Roadmap dates without changing ordinary task dates", async ({
  page,
}) => {
  const server = await schedule(page, scheduled, { start: null, end: "2026-12-20" });
  await openPlanning(page, () => page.goto(roadmap));
  const bar = page.getByRole("button", { name: /^Open Book train/ });
  await expect(bar).toHaveAccessibleName(/due 20 Dec/);
  await expect(page.locator(".timeline-bar")).toHaveAttribute("data-point", "true");
  await button(page, "Change due date for Book train").click();
  const dates = page.getByRole("dialog", { name: "Roadmap Dates" });
  await expect(dates.getByLabel("Start")).toHaveValue("");
  await expect(dates.getByLabel("Due")).toHaveValue("2026-12-20");
  await dates.getByLabel("Start").fill("2026-12-16");
  await button(page, "Save Changes").click();
  await expect(dates).toHaveCount(0);
  await expect(bar).toHaveAccessibleName(/16 Dec to 20 Dec/);
  await expect(page.locator(".timeline-bar")).not.toHaveAttribute("data-point");
  await dragBar(page, bar, 2);
  await page.mouse.up();
  await expect(bar).toHaveAccessibleName(/18 Dec to 22 Dec/);
  expect(server.writes).toEqual([
    { revision: '"1"', body: { taskRevision: "12", start: "2026-12-16", end: "2026-12-20" } },
    { revision: '"1"', body: { taskRevision: "13", start: "2026-12-18", end: "2026-12-22" } },
  ]);
  await openPlanning(page, () => page.reload());
  await expect(bar).toHaveAccessibleName(/18 Dec to 22 Dec/);
  await page.getByRole("link", { name: "Table" }).click();
  await button(page, task.title).click();
  const details = page.getByRole("dialog", { name: "Task Details" });
  await expect(details.getByLabel("Start")).toHaveValue("2026-12-14");
  await expect(details.getByLabel("Due")).toHaveValue("2026-12-19");
});

test("a refresh mid-drag keeps the original revision and requires review after a conflict", async ({
  page,
}) => {
  const server = await schedule(page);
  await page.goto(roadmap);
  const bar = page.getByRole("button", { name: /^Open Book train/ });
  await dragBar(page, bar, 2);
  server.task = { ...scheduled, title: "Book ferry", revision: "25", end: "2026-12-18" };
  server.viewRevision = "2";
  const refreshed = page.waitForResponse((response) =>
    response.url().includes(`${projectPath}/views/${viewIds.roadmap}/roadmap-tasks?`)
  );
  await button(page, "Refresh").evaluate((element: HTMLButtonElement) => element.click());
  await refreshed;
  await expect(button(page, "Refresh")).toBeEnabled();
  await page.mouse.up();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("alert")).toContainText("task changed");
  await dialog.getByRole("button", { name: "Refresh" }).click();
  await expect(dialog.getByLabel("Task title")).toHaveValue("Book ferry");
  await expect(dialog.getByLabel("Start")).toHaveValue("2026-12-16");
  await expect(dialog.getByLabel("Due")).toHaveValue("2026-12-21");
  await expect(dialog.getByRole("status")).toContainText("2026-12-18");
  const dates = { start: "2026-12-16", end: "2026-12-21" };
  expect(server.writes).toEqual([{ revision: '"1"', body: { taskRevision: "12", ...dates } }]);
  await button(page, "Save Changes").click();
  await expect(page.getByRole("button", { name: /^Open Book ferry/ })).toHaveAccessibleName(
    /16 Dec to 21 Dec/
  );
  expect(server.writes).toEqual([
    { revision: '"1"', body: { taskRevision: "12", ...dates } },
    { revision: '"2"', body: { taskRevision: "25", ...dates } },
  ]);
});

test("archived Roadmaps expose no editable bars", async ({ page }) => {
  const server = await schedule(page);
  await page.route("**/web/api/v1/projects?*", (route) =>
    route.fulfill(
      list(route.request().url().includes("archived=true") ? [{ ...project, archived: true }] : [])
    )
  );
  await openPlanning(page, () => page.goto(roadmap));
  const bar = page.getByRole("button", { name: /^Open Book train/ });
  await expect(bar).toBeDisabled();
  await expect(button(page, task.title)).toBeDisabled();
  await expect(button(page, "Change due date for Book train")).toBeDisabled();
  await dragBar(page, bar, 2);
  await page.mouse.up();
  await expect(bar).toHaveAccessibleName(/14 Dec to 19 Dec/);
  expect(server.writes).toEqual([]);
});

test.describe("phone Roadmap", () => {
  test.use({ isMobile: true, hasTouch: true, viewport: { width: 390, height: 844 } });

  test("touch moves and resizes a saved task, then reopens its dates", async ({
    page,
    context,
  }) => {
    const server = await schedule(page);
    await page.goto(roadmap);
    const session = await context.newCDPSession(page);
    const timeline = page.locator(".timeline-scroll");
    await timeline.evaluate((element) => {
      element.scrollLeft = element.scrollWidth;
    });
    const day = (await bounds(page.locator(".timeline-track"))).width / 42;
    const bar = page.getByRole("button", { name: /^Open Book train/ });
    async function swipe(control: Locator, days: number) {
      await expect(control).toBeInViewport();
      const { x, y } = await bounds(control);
      await session.send("Input.dispatchTouchEvent", {
        type: "touchStart",
        touchPoints: [{ x, y }],
      });
      await session.send("Input.dispatchTouchEvent", {
        type: "touchMove",
        touchPoints: [{ x: x + days * day, y }],
      });
      await session.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    }
    await swipe(bar, 2);
    await expect(bar).toHaveAccessibleName(/16 Dec to 21 Dec/);
    await swipe(button(page, "Change start date for Book train"), 1);
    await expect(bar).toHaveAccessibleName(/17 Dec to 21 Dec/);
    expect(server.writes).toEqual([
      { revision: '"1"', body: { taskRevision: "12", start: "2026-12-16", end: "2026-12-21" } },
      { revision: '"1"', body: { taskRevision: "13", start: "2026-12-17", end: "2026-12-21" } },
    ]);
    await page.reload();
    await button(page, task.title).tap();
    const dialog = page.getByRole("dialog");
    await expect(dialog.getByLabel("Start")).toHaveValue("2026-12-17");
    await expect(dialog.getByLabel("Due")).toHaveValue("2026-12-21");
  });
});
