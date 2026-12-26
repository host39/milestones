import { expect, type Page } from "@playwright/test";
import {
  initialRevision,
  openPlanning,
  projectUrl,
  setup,
  task,
  viewsPath,
} from "./fixtures/order";
import { test } from "./fixtures/test";
import { projectViews, viewIds } from "./fixtures/views";

const table = `${projectUrl}/${viewIds.table}`;
const board = `${projectUrl}/${viewIds.board}`;
const me = "**/web/api/auth/me";
const account = {
  id: "01994860-38b2-7123-8316-78234be12230",
  username: "casey",
  displayName: "Casey Chen",
  role: "administrator",
  pending: false,
  disabled: false,
  createdAt: task.createdAt,
  updatedAt: task.updatedAt,
};
const button = (page: Page, name: string) => page.getByRole("button", { name, exact: true });

async function network(page: Page, event: "online" | "offline") {
  await page.evaluate((name) => window.dispatchEvent(new Event(name)), event);
}

test("keeps a task draft locked until identity and the current view are fresh", async ({
  page,
}) => {
  const server = await setup(page, "table");
  const authStarted = Promise.withResolvers<void>();
  const releaseAuth = Promise.withResolvers<void>();
  const releaseView = Promise.withResolvers<void>();
  await page.route("**/web/api/v1/changes/stream", (route) =>
    route.fulfill({ contentType: "text/event-stream", body: "retry: 60000\n\n" })
  );
  await page.goto(table);
  await button(page, task.title).click();
  const dialog = page.getByRole("dialog", { name: "Task Details" });
  const title = dialog.getByLabel("Task title");
  const save = dialog.getByRole("button", { name: "Save Changes", exact: true });
  await title.fill("Book both trains");

  try {
    await page.context().setOffline(true);
    await expect(dialog.getByText(/^Offline/)).toBeVisible();
    await expect(title).toHaveValue("Book both trains");
    await expect(save).toBeDisabled();
    await dialog.locator("form").evaluate((form: HTMLFormElement) => form.requestSubmit());
    expect(server.statusWrites).toEqual([]);

    await page.route(me, async (route) => {
      authStarted.resolve();
      await releaseAuth.promise;
      return route.fulfill({ json: { data: account } });
    });
    server.beforeTaskPage = releaseView.promise;
    await page.context().setOffline(false);
    await authStarted.promise;
    await expect(dialog.getByText(/^Reconnecting/)).toBeVisible();
    await expect(save).toBeDisabled();
    const loading = page.waitForRequest((request) =>
      request.url().includes(`${viewsPath}/${viewIds.table}/tasks?`)
    );
    releaseAuth.resolve();
    await loading;
    await expect(title).toHaveValue("Book both trains");
    await expect(save).toBeDisabled();
    await dialog.locator("form").evaluate((form: HTMLFormElement) => form.requestSubmit());
    expect(server.statusWrites).toEqual([]);

    releaseView.resolve();
    await expect(save).toBeEnabled();
    await save.click();
    await expect(dialog).toHaveCount(0);
    expect(server.statusWrites).toEqual([
      { ifMatch: `"${task.revision}"`, input: { title: "Book both trains" } },
    ]);
  } finally {
    releaseAuth.resolve();
    releaseView.resolve();
  }
});

test("keeps the snapshot after a failed reconnect and clears it at an authoritative denial", async ({
  page,
}) => {
  await setup(page, "table");
  await openPlanning(page, () => page.goto(table));
  await expect(button(page, task.title)).toBeVisible();
  await button(page, "New Task").click();
  const dialog = page.getByRole("dialog", { name: "New Task", exact: true });
  await dialog.getByLabel("Task Name").fill("Do not send");
  const submit = dialog.getByRole("button", { name: "Create Task", exact: true });
  let attemptedCreates = 0;
  page.on("request", (request) => {
    if (request.method() === "POST" && request.url().endsWith("/tasks")) attemptedCreates++;
  });
  await network(page, "offline");
  await expect(dialog.getByText(/^Offline/)).toBeVisible();
  await expect(submit).toBeDisabled();
  await dialog.locator("form").evaluate((form: HTMLFormElement) => form.requestSubmit());
  expect(attemptedCreates).toBe(0);

  await page.route(me, (route) => route.fulfill({ status: 503 }));
  const failed = page.waitForResponse(
    (response) => response.url().endsWith("/web/api/auth/me") && response.status() === 503
  );
  await network(page, "online");
  await failed;
  await expect(dialog.getByLabel("Task Name")).toHaveValue("Do not send");
  await expect(submit).toBeDisabled();

  await page.route(me, (route) => route.fulfill({ status: 401 }));
  await page.route("**/web/api/auth/setup", (route) => route.fulfill({ status: 503 }));
  await dialog.getByRole("button", { name: "Retry Connection" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(button(page, task.title)).toHaveCount(0);
  await expect(page.getByRole("alert")).toContainText("sign-in service");
});

test("does not abort or replay an issued move when going offline", async ({ page }) => {
  const server = await setup(page);
  const moveStarted = Promise.withResolvers<void>();
  const releaseMove = Promise.withResolvers<void>();
  const path = `${viewsPath}/${viewIds.board}/tasks/${task.id}/move`;
  const view = projectViews(task.projectId).find(({ layout }) => layout === "board");
  expect(view).toBeDefined();
  let attempts = 0;
  await page.route(path, async (route) => {
    attempts++;
    moveStarted.resolve();
    await releaseMove.promise;
    server.task = { ...server.task, status: "inProgress" };
    server.revision = (BigInt(initialRevision) + 1n).toString();
    return route.fulfill({
      headers: { ETag: `"${server.revision}"` },
      json: { data: { ...view, revision: server.revision } },
    });
  });
  try {
    await page.goto(board);
    const move = button(page, `Move ${task.title}`);
    await move.press("ArrowRight");
    await moveStarted.promise;
    await network(page, "offline");
    await expect(page.getByText(/^Offline/)).toBeVisible();
    const finished = page.waitForEvent("requestfinished", (request) =>
      request.url().endsWith(path)
    );
    releaseMove.resolve();
    await finished;
    await expect(move).toBeDisabled();
    await network(page, "online");
    await expect(
      page.getByRole("region", { name: "In Progress", exact: true }).getByRole("button", {
        name: `Move ${task.title}`,
      })
    ).toBeEnabled();
    expect(attempts).toBe(1);
  } finally {
    releaseMove.resolve();
  }
});

test("an account change drops the old view even before a new session can be verified", async ({
  page,
}) => {
  const server = await setup(page, "table");
  await page.route("**/web/api/v1/changes/stream", (route) =>
    route.fulfill({ contentType: "text/event-stream", body: "retry: 60000\n\n" })
  );
  await openPlanning(page, () => page.goto(table));
  await expect(button(page, task.title)).toBeVisible();
  await network(page, "offline");
  await expect(button(page, task.title)).toBeVisible();

  const delayed = Promise.withResolvers<void>();
  const started = Promise.withResolvers<void>();
  const nextAccount = {
    ...account,
    id: "01994860-38b2-7123-8316-78234be12237",
    username: "robin",
    displayName: "Robin Li",
  };
  await page.route(me, async (route) => {
    started.resolve();
    await delayed.promise;
    return route.fulfill({ json: { data: nextAccount } });
  });
  try {
    await page.evaluate(() => {
      const channel = new BroadcastChannel("milestones.session");
      channel.postMessage("changed");
      channel.close();
    });
    await started.promise;
    await expect(button(page, "Casey Chen menu")).toHaveCount(0);
    await expect(button(page, task.title)).toHaveCount(0);
    server.task = { ...server.task, title: "Robin's task" };
    await network(page, "online");
    delayed.resolve();
    await expect(button(page, "Robin Li menu")).toBeVisible();
    await expect(button(page, "Robin's task")).toBeVisible();
    await expect(button(page, task.title)).toHaveCount(0);
  } finally {
    delayed.resolve();
  }
});

test("hides planning before the browser freezes the page and verifies again after restore", async ({
  page,
}) => {
  const server = await setup(page, "table");
  const oldCheck = Promise.withResolvers<void>();
  const releaseOldCheck = Promise.withResolvers<void>();
  const restoredCheck = Promise.withResolvers<void>();
  const releaseRestoredCheck = Promise.withResolvers<void>();
  const releaseView = Promise.withResolvers<void>();
  const next = { ...account, id: "01994860-38b2-7123-8316-78234be12237", displayName: "Robin Li" };
  let checks = 0;
  await page.route(me, async (route) => {
    const check = ++checks;
    if (check === 2) {
      oldCheck.resolve();
      await releaseOldCheck.promise;
    }
    if (check === 3) {
      restoredCheck.resolve();
      await releaseRestoredCheck.promise;
    }
    return route.fulfill({ json: { data: check > 2 ? next : account } });
  });
  await page.route("**/web/api/v1/changes/stream", (route) =>
    route.fulfill({ contentType: "text/event-stream", body: "retry: 60000\n\n" })
  );
  try {
    await openPlanning(page, () => page.goto(table));
    await expect(button(page, task.title)).toBeVisible();
    await page.evaluate(() => window.dispatchEvent(new Event("focus")));
    await oldCheck.promise;

    const frozenContents = await page.evaluate(() => {
      window.dispatchEvent(new PageTransitionEvent("pagehide", { persisted: true }));
      return document.body.textContent;
    });
    expect(frozenContents).not.toContain(task.title);
    expect(frozenContents).not.toContain("Casey Chen");
    const settled = page.waitForEvent("requestfinished", (request) =>
      request.url().endsWith("/web/api/auth/me")
    );
    releaseOldCheck.resolve();
    await settled;
    await expect(button(page, task.title)).toHaveCount(0);
    expect(checks).toBe(2);

    server.task = { ...server.task, title: "Robin's task" };
    server.beforeTaskPage = releaseView.promise;
    await page.evaluate(() =>
      window.dispatchEvent(new PageTransitionEvent("pageshow", { persisted: true }))
    );
    await restoredCheck.promise;
    await expect(button(page, "Casey Chen menu")).toHaveCount(0);
    await expect(button(page, task.title)).toHaveCount(0);

    releaseRestoredCheck.resolve();
    await expect(button(page, "Robin Li menu")).toBeVisible();
    await expect(button(page, "Robin's task")).toHaveCount(0);
    await expect(button(page, task.title)).toHaveCount(0);
    releaseView.resolve();
    await expect(button(page, "Robin's task")).toBeVisible();
  } finally {
    releaseOldCheck.resolve();
    releaseRestoredCheck.resolve();
    releaseView.resolve();
  }
});
