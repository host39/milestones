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

async function warm(page: Page) {
  await page.goto("/");
  await expect(button(page, "New")).toBeEnabled({ timeout: 15000 });
  await expect(button(page, task.title)).toBeVisible();
  expect(await snapshot(page)).toBeUndefined();
}

async function seedOldDirectory(page: Page) {
  const directory = {
    goals: [{ id: goal.id, title: goal.title, color: goal.color }],
    projects: [
      {
        id: project.id,
        title: project.title,
        goalId: goal.id,
        status: project.status,
        archived: project.archived,
      },
    ],
  };
  await page.evaluate(
    ({ owner, directory }) =>
      new Promise<void>((resolve, reject) => {
        const open = indexedDB.open("milestones-home");
        open.onerror = () => reject(open.error);
        open.onsuccess = () => {
          const db = open.result;
          const tx = db.transaction("home", "readwrite");
          const store = tx.objectStore("home");
          const epoch = crypto.randomUUID();
          store.put({ owner, epoch }, "marker");
          store.put(
            JSON.stringify({
              schema: 1,
              owner,
              epoch,
              scope: new URL("/web/api", location.origin).href,
              savedAt: Date.now(),
              directory,
            }),
            "snapshot"
          );
          tx.oncomplete = () => resolve();
          tx.onerror = () => reject(tx.error);
          db.close();
        };
      }),
    { owner: user.id, directory }
  );
  expect(await snapshot(page)).toContain(project.title);
}

test("reload waits for the current unlocked directory and removes an old readable snapshot", async ({
  page,
}) => {
  await warm(page);
  await seedOldDirectory(page);
  const check = Promise.withResolvers<void>();
  const load = Promise.withResolvers<void>();
  const writes: string[] = [];
  let reads = 0;
  let checks = 0;
  page.on("request", (request) => {
    if (request.method() !== "GET") writes.push(request.url());
  });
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
    await Promise.all([page.waitForRequest(me), page.reload()]);
    await expect.poll(() => checks).toBe(1);
    await expect(page.getByText(project.title)).toHaveCount(0);
    expect(reads).toBe(0);
    check.resolve();
    await expect.poll(() => reads).toBe(2);
    await expect.poll(() => snapshot(page)).toBeUndefined();
    await expect(page.getByText("Showing recent items.", { exact: false })).toHaveCount(0);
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
    expect(await snapshot(page)).toBeUndefined();
    expect(reads).toBe(2);
    expect(checks).toBe(1);
    expect(writes).toEqual([]);
  } finally {
    check.resolve();
    load.resolve();
  }
});

test("later pages load into the device workspace without persisting the directory", async ({
  page,
}) => {
  await warm(page);
  await page.route(goals, (route) => {
    const first = route.request().url().includes("offset=0");
    const item = first ? goal : { ...goal, id: other, title: "Second goal" };
    return route.fulfill({ json: { items: [item], total: 2 } });
  });
  await button(page, "Refresh").click();
  await expect(page.locator("main").getByText("Second goal")).toBeVisible();
  expect(await snapshot(page)).toBeUndefined();
});

test("a delayed archive page cannot cross an account switch", async ({ page }) => {
  await warm(page);
  const began = Promise.withResolvers<void>();
  const release = Promise.withResolvers<void>();
  await page.route(projects, async (route) => {
    const old = route.request().headers()["x-milestones-owner"] === user.id;
    const archived = route.request().url().includes("archived=true");
    if (old && archived) {
      began.resolve();
      await release.promise;
    }
    const items = old && archived ? [{ ...project, archived, title: "Earlier archive" }] : [];
    await route.fulfill({ json: { items, total: items.length } });
  });
  try {
    await button(page, "Refresh").click();
    await began.promise;
    await page.route(me, (route) =>
      route.fulfill({ json: { data: { ...user, id: other, displayName: "Robin Li" } } })
    );
    await page.evaluate(() => {
      const channel = new BroadcastChannel("milestones.session");
      channel.postMessage("changed");
      channel.close();
    });
    await expect(button(page, "Robin Li menu")).toBeVisible();
    release.resolve();
    await expect(button(page, "Add Goal")).toBeEnabled();
    await expect(page.getByText("Earlier archive")).toHaveCount(0);
    await expect(page.getByText(project.title)).toHaveCount(0);
    expect(await snapshot(page)).toBeUndefined();
  } finally {
    release.resolve();
  }
});

test("locking the vault clears Home titles instead of reopening the prior workspace", async ({
  page,
}) => {
  await warm(page);
  await page.evaluate(() => sessionStorage.setItem("test-device-locked", "1"));
  await page.route(projects, (route) =>
    route.fulfill({
      status: 409,
      json: { error: "The account is locked.", code: "ENCRYPTION_LOCKED" },
    })
  );
  await page.route("**/web/api/auth/vault", (route) => route.fulfill({ status: 503 }));
  await button(page, "Refresh").click();
  await expect(page.getByText(project.title)).toHaveCount(0);
  expect(await snapshot(page)).toBeUndefined();
});

test("sign-out purges the directory before the logout request settles", async ({ page }) => {
  await warm(page);
  await seedOldDirectory(page);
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
    expect(await snapshot(page)).toBeUndefined();
    await expect(page.getByText(project.title)).toHaveCount(0);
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
  await seedOldDirectory(page);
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
  await seedOldDirectory(page);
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
