import type { TaskDto } from "@milestones/contracts";
import { expect, type Page } from "@playwright/test";
import { test } from "./fixtures/test";

const date = "2026-03-25T00:00:00Z";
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
const other = "01994860-38b2-7123-8316-78234be12237";
const fields = {
  createdAt: date,
  updatedAt: date,
  revision: "12",
  description: "Private notes",
  icon: "",
  color: null,
};
const goal = {
  ...fields,
  id: "01994860-38b2-7123-8316-78234be12231",
  title: "Visit Portugal",
  order: 0,
};
const project = {
  ...fields,
  id: "01994860-38b2-7123-8316-78234be12232",
  goalId: goal.id,
  title: "Lisbon",
  status: "inProgress",
  archived: false,
  readme: "Private readme",
  start: null,
  end: null,
};
const task: TaskDto = {
  id: "01994860-38b2-7123-8316-78234be12233",
  projectId: project.id,
  parentTaskId: null,
  assignees: [],
  createdAt: date,
  updatedAt: date,
  revision: "12",
  title: "Book a train",
  status: "todo",
  order: 0,
  priority: "medium",
  description: "",
  start: null,
  end: "2026-03-26",
  estimate: null,
  trackedMinutes: null,
};
const me = "**/web/api/auth/me";
const goals = "**/web/api/v1/goals?*";
const projects = "**/web/api/v1/projects?*";
const proof = { "X-Milestones-Owner": user.id };
const button = (page: Page, name: string) => page.getByRole("button", { name, exact: true });

function snapshot(page: Page) {
  return page.evaluate(
    () =>
      new Promise<string | undefined>((resolve, reject) => {
        const open = indexedDB.open("milestones-home");
        open.onerror = () => reject(open.error);
        open.onsuccess = () => {
          const db = open.result;
          const request = db.transaction("home").objectStore("home").get("snapshot");
          request.onsuccess = () => resolve(request.result);
          request.onerror = () => reject(request.error);
          db.close();
        };
      })
  );
}

test.beforeEach(async ({ page }) => {
  await page.route(me, (route) => route.fulfill({ json: { data: user } }));
  await page.route("**/web/api/v1/changes/stream", (route) =>
    route.fulfill({ contentType: "text/event-stream", body: "retry: 60000\n\n" })
  );
  await page.route("**/web/api/v1/planning/open-tasks?*", (route) =>
    route.fulfill({ headers: proof, json: { items: [task], total: 1 } })
  );
  await page.route(goals, (route) =>
    route.fulfill({ headers: proof, json: { items: [goal], total: 1 } })
  );
  await page.route(projects, (route) => {
    const items = route.request().url().includes("archived=true") ? [] : [project];
    return route.fulfill({ headers: proof, json: { items, total: items.length } });
  });
});

async function revealPlanning(page: Page) {
  const fallback = page.getByText("Opening Milestones");
  await expect(fallback.or(button(page, "New"))).toBeVisible();
  // React throttles Suspense reveals for 300 ms after the fallback appears.
  await page.clock.runFor(300);
}

async function warm(page: Page) {
  // Exercise a timely IndexedDB response independent of CI storage latency.
  await page.clock.install();
  await page.clock.pauseAt(new Date(Date.now() + 60_000));
  await Promise.all([page.waitForRequest(me), page.goto("/")]);
  await revealPlanning(page);
  await expect(button(page, "New")).toBeEnabled();
  await expect.poll(() => snapshot(page)).toContain(project.title);
  await page.clock.resume();
}

test("shows only a verified recent directory until the complete home refresh replaces it", async ({
  page,
}) => {
  const writes: string[] = [];
  page.on("request", (request) => {
    if (request.method() !== "GET") writes.push(request.url());
  });
  await warm(page);
  await expect(button(page, task.title)).toBeVisible();
  await button(page, "Add Goal").click();
  await page.getByLabel("Goal Name").fill("Private draft");
  const raw = await snapshot(page);
  expect(JSON.parse(raw ?? "").directory).toEqual({
    goals: [{ id: goal.id, title: goal.title, color: null }],
    projects: [
      {
        id: project.id,
        title: project.title,
        goalId: goal.id,
        status: "inProgress",
        archived: false,
      },
    ],
  });
  expect(raw).not.toMatch(/Private|Casey/);
  expect(raw).not.toContain(task.title);

  const check = Promise.withResolvers<void>();
  const load = Promise.withResolvers<void>();
  let reads = 0;
  let checks = 0;
  await page.route(me, async (route) => {
    checks++;
    await check.promise;
    await route.fulfill({ json: { data: user } });
  });
  await page.route(projects, async (route) => {
    reads++;
    const archived = route.request().url().includes("archived=true");
    if (archived) await load.promise;
    const items = archived ? [] : [{ ...project, title: "Porto" }];
    await route.fulfill({ headers: proof, json: { items, total: items.length } });
  });
  try {
    // Resume wall-clock timers after verifying the cache read and replacement write.
    await page.clock.pauseAt(new Date(Date.now() + 120_000));
    await Promise.all([page.waitForRequest(me), page.reload()]);
    await expect.poll(() => checks).toBe(1);
    await expect(page.getByText(project.title)).toHaveCount(0);
    expect(reads).toBe(0);
    check.resolve();
    await revealPlanning(page);
    await expect(page.getByText("Showing recent items.", { exact: false })).toBeVisible();
    await expect(page.locator("main").getByText(project.title)).toBeVisible();
    await expect(page.getByText("Private notes")).toHaveCount(0);
    await expect(button(page, task.title)).toHaveCount(0);
    await expect(button(page, "New")).toBeDisabled();
    await expect(button(page, "Add Goal")).toBeDisabled();
    await expect(page.getByRole("dialog")).toHaveCount(0);
    load.resolve();
    await expect(page.locator(".project-card").getByText("Porto")).toBeVisible();
    await expect(page.getByText(project.title)).toHaveCount(0);
    await expect(page.getByText("Private notes")).toBeVisible();
    await expect(button(page, "New")).toBeEnabled();
    await expect.poll(() => snapshot(page)).toContain("Porto");
    await page.clock.resume();
    expect(reads).toBe(2);
    expect(checks).toBe(1);
    expect(writes).toEqual([]);
  } finally {
    check.resolve();
    load.resolve();
  }
});

test("one unproven later page invalidates the previous snapshot", async ({ page }) => {
  await warm(page);
  await page.route(goals, (route) => {
    const first = route.request().url().includes("offset=0");
    const item = first ? goal : { ...goal, id: other, title: "Second goal" };
    return route.fulfill({ headers: first ? proof : {}, json: { items: [item], total: 2 } });
  });
  await button(page, "Refresh").click();
  await expect(page.locator("main").getByText("Second goal")).toBeVisible();
  await expect.poll(() => snapshot(page)).toBeUndefined();
});

test("a foreign archive page clears planning and rechecks once even for the same account", async ({
  page,
}) => {
  await warm(page);
  let checks = 0;
  await page.route(me, (route) => {
    checks++;
    return route.fulfill({ json: { data: user } });
  });
  await page.route(projects, (route) => {
    const archived = route.request().url().includes("archived=true");
    const items = archived ? [{ ...project, archived, title: "Other account" }] : [];
    return route.fulfill({
      headers: archived ? { "X-Milestones-Owner": other } : proof,
      json: { items, total: items.length },
    });
  });
  await button(page, "Refresh").click();
  await expect(page.getByRole("alert")).toContainText("Couldn’t load");
  await expect.poll(() => checks).toBe(1);
  await expect.poll(() => snapshot(page)).toBeUndefined();
  await expect(page.getByText(project.title)).toHaveCount(0);
  await expect(page.getByText("Other account")).toHaveCount(0);
  await expect(button(page, "Try Again")).toBeEnabled();
  expect(checks).toBe(1);
});

test("learning that another browser enabled encryption purges readable Home titles", async ({
  page,
}) => {
  await warm(page);
  await page.route(projects, (route) =>
    route.fulfill({
      status: 409,
      json: { error: "The account is encrypted.", code: "ACCOUNT_ENCRYPTED" },
    })
  );
  await page.route("**/web/api/v1/sealed", (route) => route.fulfill({ status: 503 }));
  await button(page, "Refresh").click();
  await expect.poll(() => snapshot(page)).toBeUndefined();
  await expect(page.getByText(project.title)).toHaveCount(0);
});

test("sign-out purges the directory before the logout request settles", async ({ page }) => {
  await warm(page);
  const release = Promise.withResolvers<void>();
  await page.route("**/web/api/auth/logout", async (route) => {
    await release.promise;
    await route.fulfill({ status: 204 });
  });
  try {
    await button(page, "Casey Chen menu").click();
    await button(page, "Sign Out").click();
    await expect(page.getByText(project.title)).toHaveCount(0);
    await expect.poll(() => snapshot(page)).toBeUndefined();
  } finally {
    release.resolve();
  }
});

test("delayed identity cannot reclaim the directory after another tab changes accounts", async ({
  page,
}) => {
  await warm(page);
  const stale = Promise.withResolvers<void>();
  const fresh = Promise.withResolvers<void>();
  const directory = Promise.withResolvers<void>();
  let checks = 0;
  await page.route(me, async (route) => {
    const first = ++checks === 1;
    await (first ? stale : fresh).promise;
    await route.fulfill({
      json: { data: first ? user : { ...user, id: other, displayName: "Robin Li" } },
    });
  });
  await page.route(projects, async (route) => {
    await directory.promise;
    await route.fulfill({
      headers: { "X-Milestones-Owner": other },
      json: { items: [], total: 0 },
    });
  });
  await page.route(goals, (route) =>
    route.fulfill({ headers: { "X-Milestones-Owner": other }, json: { items: [], total: 0 } })
  );
  try {
    await page.evaluate(() => window.dispatchEvent(new Event("focus")));
    await expect.poll(() => checks).toBe(1);
    await page.evaluate(() => {
      const channel = new BroadcastChannel("milestones.session");
      channel.postMessage("changed");
      channel.close();
    });
    await expect.poll(() => checks).toBe(2);
    await expect.poll(() => snapshot(page)).toBeUndefined();
    await expect(page.getByText(project.title)).toHaveCount(0);
    fresh.resolve();
    await expect(button(page, "Robin Li menu")).toBeVisible();
    const response = page.waitForResponse(me);
    stale.resolve();
    await response;
    directory.resolve();
    await expect(button(page, "Add Goal")).toBeEnabled();
    await expect.poll(() => snapshot(page)).toContain(other);
    await expect(page.getByText(project.title)).toHaveCount(0);
    expect(await snapshot(page)).not.toContain(user.id);
  } finally {
    stale.resolve();
    fresh.resolve();
    directory.resolve();
  }
});

for (const mode of ["denied", "blocked"]) {
  test(`home works with ${mode} storage`, async ({ page }) => {
    await page.addInitScript((mode) => {
      Object.defineProperty(indexedDB, "open", {
        value() {
          if (mode === "denied") throw new DOMException("Denied", "SecurityError");
          return {};
        },
      });
    }, mode);
    await page.goto("/");
    await expect(button(page, "New")).toBeEnabled();
    await expect(page.locator(".project-card").getByText(project.title)).toBeVisible();
  });
}

test("an unreachable session leaves the shell public and a disabled account clears the directory", async ({
  page,
}) => {
  await warm(page);
  await page.route(me, (route) => route.abort("internetdisconnected"));
  await page.reload();
  await expect(page.getByRole("alert")).toContainText("sign-in service");
  await expect(page.getByText(project.title)).toHaveCount(0);
  expect(await snapshot(page)).toContain(project.title);
  await page.route(me, (route) => route.fulfill({ json: { data: { ...user, disabled: true } } }));
  await button(page, "Try Again").click();
  await expect(page.getByText(/account is disabled/)).toBeVisible();
  await expect(page.getByText(project.title)).toHaveCount(0);
  await expect.poll(() => snapshot(page)).toBeUndefined();
});

test("freezing the page revokes the home lease before restoration", async ({ page }) => {
  await warm(page);
  const hidden = await page.evaluate(() => {
    window.dispatchEvent(new PageTransitionEvent("pagehide", { persisted: true }));
    return document.body.textContent;
  });
  expect(hidden).not.toContain(project.title);
  await expect.poll(() => snapshot(page)).toBeUndefined();
  await page.route(me, (route) => route.fulfill({ status: 403 }));
  await page.evaluate(() =>
    window.dispatchEvent(new PageTransitionEvent("pageshow", { persisted: true }))
  );
  await expect(page.getByRole("alert")).toContainText("sign-in service");
  await expect(page.getByText(project.title)).toHaveCount(0);
});
