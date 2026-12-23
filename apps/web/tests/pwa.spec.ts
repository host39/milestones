import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { test as base, chromium, expect } from "@playwright/test";

// Chromium's installability checks require a regular, disposable browser profile.
const test = base.extend({
  context: async ({ browserName, baseURL, headless, launchOptions, serviceWorkers }, use) => {
    test.skip(browserName !== "chromium", "Chromium installability checks");
    const profile = await mkdtemp(path.join(tmpdir(), "milestones-pwa-"));
    try {
      const context = await chromium.launchPersistentContext(profile, {
        ...launchOptions,
        channel: "chromium",
        baseURL,
        headless,
        serviceWorkers,
      });
      try {
        await use(context);
      } finally {
        await context.close();
      }
    } finally {
      await rm(profile, { recursive: true, force: true });
    }
  },
  page: async ({ context }, use) => {
    const [page] = context.pages();
    if (!page) throw new Error("The regular Chromium profile has no startup page.");
    await use(page);
  },
});

// The other browser specs continue to route API requests without a service worker.
test.use({ serviceWorkers: "allow" });

const session = "/web/api/auth/me";
const stream = "/web/api/v1/changes/stream";
const attachment =
  "/web/api/v1/tasks/01994860-38b2-7123-8316-78234be12233/attachments/01994860-38b2-7123-8316-78234be12234";
const workspace = "/#/goals";
const user = {
  id: "01994860-38b2-7123-8316-78234be12230",
  username: "casey",
  displayName: "Casey Chen",
  role: "user",
  pending: true,
  disabled: false,
  revision: "1",
  createdAt: "2026-03-25T00:00:00Z",
  updatedAt: "2026-03-25T00:00:00Z",
};

test("installs a public shell and reloads offline without serving cached account data", async ({
  page,
  context,
}) => {
  const api = "**/web/api/**";
  await context.route(api, (route) => {
    switch (new URL(route.request().url()).pathname) {
      case session:
        return route.fulfill({ json: { data: user } });
      case stream:
        return route.fulfill({
          contentType: "text/event-stream",
          body: "event: cursor\ndata: 42\n\n",
        });
      case attachment:
        return route.fulfill({ body: "Private Attachment" });
      default:
        return route.abort();
    }
  });
  await page.goto("/favicon.svg");
  await page.evaluate(async () => {
    await caches.open("another-app-cache");
    await caches.open(`milestones-public-shell-${"0".repeat(64)}`);
    await caches.open(`milestones-public-shell-${"1".repeat(64)}`);
  });
  await page.goto(workspace);
  await expect(page.getByRole("heading", { name: user.displayName })).toBeVisible();
  // Wait for installation before checking a reload controlled by the active worker.
  await expect
    .poll(() =>
      page.evaluate(async () => (await navigator.serviceWorker.getRegistration("/"))?.active?.state)
    )
    .toBe("activated");
  const account = page.waitForResponse((response) => new URL(response.url()).pathname === session);
  await page.reload();
  expect((await account).fromServiceWorker()).toBe(false);
  await expect(page.getByRole("heading", { name: user.displayName })).toBeVisible();
  await expect
    .poll(() => page.evaluate(() => navigator.serviceWorker.controller?.scriptURL))
    .toMatch(/\/pwa-worker\.js$/);

  const devtools = await context.newCDPSession(page);
  const manifest = await devtools.send("Page.getAppManifest");
  expect(manifest.errors).toEqual([]);
  expect(JSON.parse(manifest.data ?? "")).toMatchObject({
    name: "Milestones",
    id: "/",
    start_url: "/",
    scope: "/",
    display: "standalone",
    icons: [
      { src: "/static/image/android-chrome-192.png", sizes: "192x192" },
      { src: "/static/image/android-chrome-512.png", sizes: "512x512" },
    ],
  });
  expect((await devtools.send("Page.getInstallabilityErrors")).installabilityErrors).toEqual([]);

  const privatePaths = [session, stream, attachment];
  const replies = await page.evaluate(
    (paths) => Promise.all(paths.map(async (path) => (await fetch(path)).text())),
    privatePaths
  );
  expect(replies[0]).toContain(user.displayName);
  expect(replies[1]).toContain("event: cursor");
  expect(replies[2]).toBe("Private Attachment");
  const cached = await page.evaluate(async () => {
    const names = await caches.keys();
    const entries = await Promise.all(names.map(async (name) => (await caches.open(name)).keys()));
    return { names, paths: entries.flat().map(({ url }) => new URL(url).pathname) };
  });
  expect(cached.names).toEqual([
    "another-app-cache",
    // Pages of the release before this one can still be open.
    `milestones-public-shell-${"1".repeat(64)}`,
    expect.stringMatching(/^milestones-public-shell-[a-f0-9]{64}$/),
  ]);
  expect(cached.names).not.toContain(`milestones-public-shell-${"0".repeat(64)}`);
  expect(cached.paths).toContain("/");
  expect(cached.paths).toContainEqual(
    expect.stringMatching(/^\/static\/js\/index\.[a-f0-9]{10}\.js$/)
  );
  expect(
    cached.paths.every(
      (path) =>
        path === "/" || /^\/static\/[^?]+\.[a-f0-9]{10}\.(?:js|css|woff2|svg|png)$/.test(path)
    )
  ).toBe(true);

  // Remove the mock so it cannot make a private request look online in an offline context.
  await context.unroute(api);
  await context.setOffline(true);
  const response = await page.reload();
  expect(response?.fromServiceWorker()).toBe(true);
  await expect(page).toHaveURL(/\/#\/goals$/);
  await expect(page.getByRole("alert")).toContainText("Can’t reach the Milestones sign-in service");
  await expect(page.getByRole("heading", { name: user.displayName })).toHaveCount(0);
  const offline = await page.evaluate(
    (paths) =>
      Promise.allSettled(paths.map((path) => fetch(path))).then((results) =>
        results.map(({ status }) => status)
      ),
    [...privatePaths, "/"]
  );
  expect(offline).toEqual(["rejected", "rejected", "rejected", "rejected"]);
  await context.setOffline(false);
  const displayName = "Fresh Session";
  await context.route(`**${session}`, (route) =>
    route.fulfill({ json: { data: { ...user, displayName } } })
  );
  await page.getByRole("button", { name: "Try Again" }).click();
  await expect(page.getByRole("heading", { name: displayName })).toBeVisible();

  await context.setOffline(true);
  await expect(page.goto("/?uncached=1#/goals")).rejects.toThrow("ERR_INTERNET_DISCONNECTED");
});

test("does not register the browser worker in the native workspace", async ({ page }) => {
  await page.addInitScript(() => Object.defineProperty(window, "isTauri", { value: true }));
  await page.goto(workspace);
  await expect(page.getByRole("button", { name: "New Goal" })).toBeVisible();
  const registrations = await page.evaluate(() => navigator.serviceWorker.getRegistrations());
  expect(registrations).toHaveLength(0);
});
