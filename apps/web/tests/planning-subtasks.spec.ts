import type {
  AppLinkDto,
  CreateTaskRequest,
  PatchTaskRequest,
  TaskDto,
} from "@milestones/contracts";
import { expect, type Page } from "@playwright/test";
import { projectUrl, setup, signedInOwner, task, viewsPath } from "./fixtures/order";
import { test } from "./fixtures/test";
import { viewIds } from "./fixtures/views";

const board = `${projectUrl}/${viewIds.board}`;
const root = `${viewsPath.replace(/\/views$/, "")}/tasks/${task.id}`;
const path = `${root}/subtasks`;
const childIds = [
  "01994860-38b2-7123-8316-78234be12251",
  "01994860-38b2-7123-8316-78234be12252",
  "01994860-38b2-7123-8316-78234be12253",
  "01994860-38b2-7123-8316-78234be12254",
];
const child = (id: string, title: string): TaskDto => ({
  ...task,
  id,
  parentTaskId: task.id,
  assignees: [],
  title,
  revision: "21",
});
const next = (revision: string) => String(BigInt(revision) + 1n);
const etag = (revision: string) => `"${revision}"`;
const button = (page: Page, name: string) => page.getByRole("button", { name, exact: true });

async function mockSubtasks(page: Page) {
  const server = await setup(page);
  const state = {
    rows: [child(childIds[0], "Find timetables"), child(childIds[1], "Compare departure times")],
    offsets: [] as number[],
    parentReads: [] as string[],
    childReads: [] as string[],
    creates: [] as { ifMatch: string; input: CreateTaskRequest }[],
    edits: [] as { ifMatch: string; input: PatchTaskRequest }[],
    reject: undefined as 401 | 412 | undefined,
    foreign: false,
    failParent: false,
  };
  const advanceParent = () => {
    server.task = { ...server.task, revision: next(server.task.revision) };
  };
  await page.route(root, (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    state.parentReads.push(server.task.revision);
    if (state.failParent) return route.fulfill({ status: 503 });
    return route.fulfill({
      json: { data: server.task },
      headers: { ETag: etag(server.task.revision) },
    });
  });
  await page.route(`${path}?*`, (route) => {
    expect(route.request().method()).toBe("GET");
    const query = new URL(route.request().url()).searchParams;
    const offset = Number(query.get("offset"));
    expect(query.get("limit")).toBe("100");
    state.offsets.push(offset);
    const items = state.rows
      .slice(offset, offset + 1)
      .map((item) => (state.foreign ? { ...item, parentTaskId: childIds[1] } : item));
    return route.fulfill({ json: { items, total: state.rows.length } });
  });
  await page.route(path, (route) => {
    const request = route.request();
    expect(request.method()).toBe("POST");
    expect(request.headers()["x-milestones-csrf"]).toBeUndefined();
    const input: CreateTaskRequest = request.postDataJSON();
    const ifMatch = request.headers()["if-match"];
    state.creates.push({ input, ifMatch });
    if (ifMatch !== etag(server.task.revision)) return route.fulfill({ status: 412 });
    const created = child(childIds[state.rows.length], input.title);
    state.rows.push(created);
    advanceParent();
    return route.fulfill({
      status: 201,
      json: { data: created },
      headers: { ETag: etag(created.revision) },
    });
  });
  await page.route(`${path}/*`, (route) => {
    const request = route.request();
    const id = new URL(request.url()).pathname.split("/").at(-1);
    const index = state.rows.findIndex((item) => item.id === id);
    if (index < 0) return route.fulfill({ status: 404 });
    const item = state.rows[index];
    if (request.method() === "GET") {
      state.childReads.push(item.revision);
      return route.fulfill({ json: { data: item }, headers: { ETag: etag(item.revision) } });
    }
    expect(request.method()).toBe("PATCH");
    expect(request.headers()["x-milestones-csrf"]).toBeUndefined();
    const input: PatchTaskRequest = request.postDataJSON();
    const ifMatch = request.headers()["if-match"];
    state.edits.push({ input, ifMatch });
    if (state.reject) {
      const status = state.reject;
      if (status === 412)
        state.rows[index] = { ...item, revision: next(item.revision), start: "2027-01-03" };
      state.reject = undefined;
      return route.fulfill({ status });
    }
    if (ifMatch !== etag(item.revision)) return route.fulfill({ status: 412 });
    const updated = { ...item, ...input, revision: next(item.revision) };
    state.rows[index] = updated;
    if ((item.status === "done") !== (updated.status === "done")) advanceParent();
    return route.fulfill({ json: { data: updated }, headers: { ETag: etag(updated.revision) } });
  });
  return { server, state };
}

async function openSubtasks(page: Page) {
  await button(page, task.title).click();
  const details = page.getByRole("dialog", { name: "Task Details", exact: true });
  await details.getByText("Subtasks", { exact: true }).click();
  return details;
}

test("opens a linked subtask from its permalink with the signed-in account", async ({ page }) => {
  const { state } = await mockSubtasks(page);
  const linked = state.rows[0];
  const permalink = `/web/api/v1/tasks/${linked.id}`;
  await page.route(permalink, (route) => {
    expect(route.request().headers()["x-milestones-owner"]).toBe(signedInOwner);
    return route.fulfill({ json: { data: linked }, headers: { ETag: etag(linked.revision) } });
  });
  await Promise.all([
    page.waitForResponse((response) => response.ok() && response.url().endsWith(permalink), {
      timeout: 15000,
    }),
    page.goto(`/#/tasks/${linked.id}`),
  ]);
  const details = page.getByRole("dialog", { name: "Subtask Details", exact: true });
  await expect(details.getByLabel("Task title", { exact: true })).toHaveValue(linked.title);
  await expect(details.getByText("Subtasks", { exact: true })).toHaveCount(0);
});

test("lists pages and creates Todo subtasks against successive parent revisions", async ({
  page,
}) => {
  const { state } = await mockSubtasks(page);
  await page.goto(board);
  const details = await openSubtasks(page);
  const children = details.getByRole("list", { name: "Subtask List" });
  await expect(children.getByRole("button")).toHaveText([
    "Find timetables",
    "Compare departure times",
  ]);
  expect(state.offsets).toEqual([0, 1]);
  const title = details.getByLabel("Subtask Title");
  const add = details.getByRole("button", { name: "Add Subtask" });
  await title.fill("Select seats");
  const parentTitle = details.getByLabel("Task title", { exact: true });
  await parentTitle.fill("Unsaved parent edit");
  await expect(add).toBeDisabled();
  await expect(children.getByRole("button", { name: "Find timetables" })).toBeDisabled();
  await title.evaluate((input: HTMLInputElement) => input.form?.requestSubmit());
  expect(state.creates).toEqual([]);
  await expect(parentTitle).toHaveValue("Unsaved parent edit");
  await parentTitle.fill(task.title);

  await add.click();
  await expect(children.getByRole("listitem").last()).toContainText("Select seats");
  await expect(children.getByRole("listitem").last()).toContainText("Todo");
  await title.fill("Pack a bag");
  await add.click();
  await expect(children.getByRole("button").last()).toHaveText("Pack a bag");
  expect(state.creates).toEqual([
    { ifMatch: '"12"', input: { title: "Select seats" } },
    { ifMatch: '"13"', input: { title: "Pack a bag" } },
  ]);
  expect(state.parentReads).toEqual(["13", "14"]);
  await page.reload();
  await openSubtasks(page);
  await expect(children.getByRole("button")).toHaveText([
    "Find timetables",
    "Compare departure times",
    "Select seats",
    "Pack a bag",
  ]);
});

test("reviews a stale leaf using the nested ETag and reads its parent before further writes", async ({
  page,
}) => {
  const { state, server } = await mockSubtasks(page);
  state.reject = 412;
  await page.goto(board);
  const details = await openSubtasks(page);
  await details.getByRole("button", { name: "Find timetables" }).click();
  const leaf = page.getByRole("dialog", { name: "Subtask Details" });
  await expect(leaf.getByText("Subtasks", { exact: true })).toHaveCount(0);
  await expect(leaf.getByLabel("Task title", { exact: true })).toBeFocused();
  await leaf.getByLabel("Task title", { exact: true }).fill("Choose a departure");
  await leaf.getByLabel("Status").selectOption("done");
  await leaf.getByLabel("Due").fill("2027-01-05");
  await leaf.getByRole("button", { name: "Save Changes" }).click();
  await expect(leaf.getByRole("alert")).toContainText("The task changed");
  await leaf.getByRole("button", { name: "Refresh", exact: true }).click();
  await expect(leaf.getByRole("status")).toContainText("Review your edits before saving");
  await expect(leaf.getByLabel("Task title", { exact: true })).toHaveValue("Choose a departure");
  await expect(leaf.getByLabel("Start")).toHaveValue("2027-01-03");
  await expect(leaf.getByLabel("Due")).toHaveValue("2027-01-05");
  expect(state.edits).toHaveLength(1);
  await leaf.getByRole("button", { name: "Save Changes" }).click();
  await expect(details.getByRole("listitem").first()).toContainText("Done");
  await expect(details.getByLabel("Task title", { exact: true })).toBeFocused();
  await expect(details.getByRole("button", { name: "Choose a departure" })).toBeVisible();
  expect(state.childReads).toEqual(["21", "22"]);
  expect(state.parentReads).toEqual(["13"]);
  const input = { title: "Choose a departure", status: "done", end: "2027-01-05" };
  expect(state.edits).toEqual([
    { input, ifMatch: '"21"' },
    { input, ifMatch: '"22"' },
  ]);
  await details.getByLabel("Task title", { exact: true }).fill("Update the parent");
  await details.getByRole("button", { name: "Save Changes" }).click();
  await expect(details).toHaveCount(0);
  expect(server.statusWrites).toEqual([{ ifMatch: '"13"', input: { title: "Update the parent" } }]);
});

test("retains the subtask draft offline and blocks submission after the project is archived", async ({
  page,
}) => {
  const { state, server } = await mockSubtasks(page);
  const ready = Promise.withResolvers<void>();
  try {
    await page.goto(board);
    const details = await openSubtasks(page);
    const title = details.getByLabel("Subtask Title");
    const add = details.getByRole("button", { name: "Add Subtask" });
    await title.fill("Keep this draft");
    await page.context().setOffline(true);
    await expect(details.getByText(/^Offline/)).toBeVisible();
    await expect(title).toHaveValue("Keep this draft");
    await expect(add).toBeDisabled();
    await title.evaluate((input: HTMLInputElement) => input.form?.requestSubmit());
    expect(state.creates).toEqual([]);

    server.beforeTaskPage = ready.promise;
    const reconnect = page.waitForRequest((request) =>
      request.url().includes(`${viewsPath}/${viewIds.board}/tasks?`)
    );
    await page.context().setOffline(false);
    await reconnect;
    await expect(details.getByText(/^Reconnecting/)).toBeVisible();
    await expect(add).toBeDisabled();
    await title.evaluate((input: HTMLInputElement) => input.form?.requestSubmit());
    expect(state.creates).toEqual([]);
    ready.resolve();
    await expect(add).toBeEnabled();
    await expect(title).toHaveValue("Keep this draft");
    expect(state.creates).toEqual([]);

    server.archived = true;
    await page
      .locator('main button[aria-label="Refresh"]')
      .evaluate((element: HTMLButtonElement) => element.click());
    await expect(add).toBeDisabled();
    await expect(title).toHaveValue("Keep this draft");
    await title.evaluate((input: HTMLInputElement) => input.form?.requestSubmit());
    expect(state.creates).toEqual([]);
  } finally {
    ready.resolve();
  }
});

test("rejects a foreign list row and clears the editor on a nested authorization denial", async ({
  page,
}) => {
  const { state } = await mockSubtasks(page);
  state.foreign = true;
  await page.goto(board);
  const details = await openSubtasks(page);
  await expect(details.getByText("Couldn’t load subtasks.")).toBeVisible();
  await expect(details.getByRole("list", { name: "Subtask List" })).toHaveCount(0);
  state.foreign = false;
  await details.getByRole("button", { name: "Retry Subtasks" }).click();
  await details.getByRole("button", { name: "Find timetables" }).click();
  const leaf = page.getByRole("dialog", { name: "Subtask Details" });
  await leaf.getByLabel("Task title", { exact: true }).fill("Private draft");
  state.reject = 401;
  await leaf.getByRole("button", { name: "Save Changes" }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(page.getByText("Private draft")).toHaveCount(0);
});

test("keeps parent writes locked if the child was added but refreshing its parent failed", async ({
  page,
}) => {
  const { state } = await mockSubtasks(page);
  state.failParent = true;
  await page.goto(board);
  const details = await openSubtasks(page);
  const title = details.getByLabel("Subtask Title");
  const add = details.getByRole("button", { name: "Add Subtask" });
  await title.fill("Commit the first child");
  await add.click();
  await expect(details.getByRole("alert")).toContainText("Couldn’t refresh the parent task");
  await expect(title).toHaveValue("");
  await expect(details.getByLabel("Task title", { exact: true })).toBeDisabled();
  await expect(add).toBeDisabled();
  expect(state.creates).toEqual([{ input: { title: "Commit the first child" }, ifMatch: '"12"' }]);

  state.failParent = false;
  await details.getByRole("button", { name: "Refresh", exact: true }).click();
  await expect(details.getByRole("button", { name: "Commit the first child" })).toBeVisible();
  await title.fill("Use the refreshed parent");
  await add.click();
  await expect(details.getByRole("button", { name: "Use the refreshed parent" })).toBeVisible();
  expect(state.creates[1]).toEqual({
    input: { title: "Use the refreshed parent" },
    ifMatch: '"13"',
  });
});

test("refreshes a stale parent token without treating the unsubmitted subtask as saved", async ({
  page,
}) => {
  const { state, server } = await mockSubtasks(page);
  await page.goto(board);
  const details = await openSubtasks(page);
  const title = details.getByLabel("Subtask Title");
  const add = details.getByRole("button", { name: "Add Subtask" });
  await title.fill("Preserve this unsubmitted subtask");
  server.task = { ...server.task, revision: "13" };
  await add.click();
  await expect(details.getByRole("alert")).toContainText("The task changed");
  await expect(title).toHaveValue("Preserve this unsubmitted subtask");
  await details.getByRole("button", { name: "Refresh", exact: true }).click();
  await expect(add).toBeEnabled();
  await expect(title).toHaveValue("Preserve this unsubmitted subtask");
  await expect(details.getByText("Your edits are already saved.")).toHaveCount(0);
  expect(state.creates).toHaveLength(1);
  await add.click();
  await expect(
    details.getByRole("button", { name: "Preserve this unsubmitted subtask" })
  ).toBeVisible();
  expect(state.creates[1]).toEqual({
    input: { title: "Preserve this unsubmitted subtask" },
    ifMatch: '"13"',
  });
});

test("opens Taskies by canonical link and unlinks only the selected subtask reference", async ({
  page,
}) => {
  const { state, server } = await mockSubtasks(page);
  const owner = "01994860-38b2-7123-8316-78234be12230";
  const peer = "https://taskies.example.com/account";
  const rootLink: AppLinkDto = { app: "taskies", server: peer, id: "root?x/y#z" };
  const childLink: AppLinkDto = { app: "taskies", server: peer, id: "child id" };
  const rootAccepted = "2026-12-22T12:15:00Z";
  const childAccepted = "2026-12-21T09:30:00Z";
  const unchanged: AppLinkDto = { app: "habits", server: "https://habits.example.com", id: "walk" };
  const childLinks = [childLink, unchanged];
  const mutations: AppLinkDto[] = [];
  const peerRequests: string[] = [];
  page.on("request", (request) => {
    if (request.url().startsWith(peer)) peerRequests.push(request.url());
  });
  await page.route(`${root}/links`, (route) => {
    expect(route.request().headers()["x-milestones-owner"]).toBe(owner);
    return route.fulfill({
      json: {
        items: [rootLink],
        total: 1,
        taskiesLastChanges: [{ server: peer, id: rootLink.id, acceptedAt: rootAccepted }],
        taskiesRecurrence: [
          {
            server: rootLink.server,
            id: rootLink.id,
            nextOccurrence: "2026-12-24",
            lastCompletedAt: Date.parse("2026-12-22T12:00:00Z"),
            total: 2,
          },
        ],
      },
      headers: { ETag: etag(server.task.revision) },
    });
  });
  const scoped = `${path}/${childIds[0]}/links`;
  await page.route(scoped, (route) =>
    route.fulfill({
      json: {
        items: childLinks,
        total: childLinks.length,
        taskiesLastChanges: childLinks.includes(childLink)
          ? [{ server: peer, id: childLink.id, acceptedAt: childAccepted }]
          : [],
      },
      headers: { ETag: etag(state.rows[0].revision) },
    })
  );
  await page.route(`${scoped}/unlink`, (route) => {
    const request = route.request();
    expect(request.method()).toBe("POST");
    expect(request.headers()["x-milestones-owner"]).toBe(owner);
    expect(request.headers()["if-match"]).toBe(etag(state.rows[0].revision));
    const input: AppLinkDto = request.postDataJSON();
    mutations.push(input);
    expect(childLinks.shift()).toEqual(input);
    state.rows[0] = { ...state.rows[0], revision: next(state.rows[0].revision) };
    return route.fulfill({ status: 204 });
  });
  await page.route("/habits-connection.json", (route) => route.fulfill({ status: 404 }));

  await page.goto(board);
  const details = await openSubtasks(page);
  const open = details.getByRole("link", { name: "Open in Taskies" });
  await expect(open).toHaveAttribute("href", `${peer}/?task=root%3Fx%2Fy%23z`);
  await expect(open).toHaveAttribute("rel", "noopener noreferrer");
  const recurrence = details.getByRole("region", { name: "Taskies Links" });
  await expect(
    recurrence.getByText("Last accepted Taskies change", { exact: false })
  ).toBeVisible();
  await expect(recurrence.locator("time")).toHaveAttribute("datetime", rootAccepted);
  await expect(recurrence.getByText("Next Occurrence", { exact: true })).toBeVisible();
  await expect(recurrence.getByText("2026-12-24", { exact: true })).toBeVisible();
  await expect(recurrence.getByText("2", { exact: true })).toBeVisible();
  await details.getByRole("button", { name: "Find timetables" }).click();
  const leaf = page.getByRole("dialog", { name: "Subtask Details" });
  await expect(leaf.getByRole("region", { name: "Taskies Links" }).locator("time")).toHaveAttribute(
    "datetime",
    childAccepted
  );
  const unlink = leaf.getByRole("button", { name: "Unlink Taskies" });
  await expect(leaf.getByRole("link", { name: "Open in Taskies" })).toHaveAttribute(
    "href",
    `${peer}/?task=child+id`
  );

  await page.context().setOffline(true);
  await expect(leaf.getByText(/^Offline/)).toBeVisible();
  await expect(unlink).toBeDisabled();
  await expect(leaf.getByRole("link", { name: "Open in Taskies" })).toHaveCount(0);
  expect(mutations).toEqual([]);
  await page.context().setOffline(false);
  await expect(unlink).toBeEnabled();
  await unlink.click();
  await expect(leaf.getByRole("region", { name: "Taskies Links" })).toHaveCount(0);
  expect(mutations).toEqual([childLink]);
  expect(childLinks).toEqual([unchanged]);
  expect(peerRequests).toEqual([]);
});

test("opens one linked Taskies time snapshot without changing Milestones tracked minutes", async ({
  page,
}) => {
  const { server } = await mockSubtasks(page);
  server.task = { ...server.task, trackedMinutes: 27 };
  const timeSource = { server: "https://taskies.example.org", id: "session-source" };
  let reads = 0;
  await page.route(`${root}/links`, (route) =>
    route.fulfill({
      headers: { ETag: etag(server.task.revision) },
      json: {
        items: [{ app: "taskies", ...timeSource }],
        total: 1,
        taskiesTime: [{ ...timeSource, entryCount: 2 }],
      },
    })
  );
  await page.route(`${root}/links/taskies-time`, (route) => {
    const request = route.request();
    expect(request.method()).toBe("POST");
    expect(request.headers()["x-milestones-csrf"]).toBeUndefined();
    expect(request.postDataJSON()).toEqual(timeSource);
    reads++;
    const start = Date.parse("2026-03-01T10:00:00Z");
    return route.fulfill({
      json: {
        entries: [
          {
            id: "finished",
            startedAt: start,
            endedAt: start + 300_500,
            pausedAt: null,
            pausedMs: 200_000,
            note: "Keep raw session details",
            createdAt: start,
            updatedAt: start + 300_500,
            elapsedMs: 100_500,
          },
          {
            id: "running",
            startedAt: start + 500_000,
            endedAt: null,
            pausedAt: null,
            pausedMs: 0,
            note: "",
            createdAt: start + 500_000,
            updatedAt: start + 500_000,
            elapsedMs: null,
          },
        ],
      },
    });
  });
  await page.route("/habits-connection.json", (route) => route.fulfill({ status: 404 }));
  await page.goto(board);
  const details = await openSubtasks(page);
  const summary = details.getByText("Imported Taskies Time (2)", { exact: true });
  await expect(summary).toBeVisible();
  expect(reads).toBe(0);
  await summary.click();
  await expect(details.getByText("0h 1m 40.5s elapsed", { exact: false })).toBeVisible();
  await expect(details.getByText("Keep raw session details", { exact: true })).toBeVisible();
  await expect(details.getByText("Running in Taskies", { exact: false })).toBeVisible();
  expect(server.task.trackedMinutes).toBe(27);
  expect(reads).toBe(1);
});

test("Ask AI shares the explicitly selected task or subtask", async ({ page }) => {
  await mockSubtasks(page);
  const provider = {
    provider: "openai-compatible",
    model: "milestone-model",
    destination: "https://assistant.example.com/v1",
  };
  await page.route("**/web/api/v1/ai/provider", (route) =>
    route.fulfill({ json: { data: provider } })
  );
  const sent: { path: string; input: unknown }[] = [];
  await page.route(/\/web\/api\/v1\/ai\/.*\/chat$/, (route) => {
    sent.push({
      path: new URL(route.request().url()).pathname,
      input: route.request().postDataJSON(),
    });
    return route.fulfill({
      contentType: "text/event-stream",
      body: 'event: text\ndata: {"text":"Summary ready."}\n\nevent: done\ndata: {}\n\n',
    });
  });
  await page.goto(board);
  const details = await openSubtasks(page);
  const prompt = "What is the current schedule?";
  const input = {
    turn: { prompt, model: provider.model, destination: provider.destination, sendPrompt: true },
    sendTaskData: true,
  };
  const ai = page.getByRole("dialog", { name: "Ask AI" });
  async function send(title: string, count: number) {
    await expect(
      ai.getByText(
        `Send With Task also shares ${title}’s saved title, status, start date, and due date with this provider.`
      )
    ).toBeVisible();
    await ai.getByLabel("Prompt").fill(prompt);
    expect(sent).toHaveLength(count);
    await ai.getByRole("button", { name: "Send With Task" }).click();
    await expect(ai.getByRole("region", { name: "Response" })).toHaveText("Summary ready.");
    await ai.getByRole("button", { name: "Close Ask AI" }).click();
  }
  await details.getByRole("button", { name: "Ask AI" }).click();
  await send(task.title, 0);
  await details.getByRole("button", { name: "Find timetables" }).click();
  await page
    .getByRole("dialog", { name: "Subtask Details" })
    .getByRole("button", { name: "Ask AI" })
    .click();
  await send("Find timetables", 1);
  const taskPath = root.replace("/v1/projects/", "/v1/ai/projects/");
  expect(sent).toEqual([
    { path: `${taskPath}/chat`, input },
    { path: `${taskPath}/subtasks/${childIds[0]}/chat`, input },
  ]);
});
