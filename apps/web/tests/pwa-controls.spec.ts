import { expect, type Page } from "@playwright/test";
import { projectUrl, setup, task } from "./fixtures/order";
import { test } from "./fixtures/test";
import { viewIds } from "./fixtures/views";

type WorkerStep = "first-waiting" | "active" | "updating" | "waiting" | "repeat";
type Fixture = {
  offer: () => boolean;
  installed: () => void;
  worker: (step: WorkerStep) => void;
  registrations: number;
  prompts: number;
  messages: number;
};

declare global {
  interface Window {
    pwaTest: Fixture;
  }
}

const board = `${projectUrl}/${viewIds.board}`;
const notice = "An update is ready.";

async function mockPwa(page: Page, initialUpdate = false) {
  await page.addInitScript((initialUpdate) => {
    class Worker extends EventTarget {
      constructor(public state: ServiceWorkerState) {
        super();
      }
      postMessage() {
        window.pwaTest.messages++;
      }
    }
    const registration = Object.assign(new EventTarget(), {
      active: initialUpdate ? new Worker("activated") : (null as Worker | null),
      installing: null as Worker | null,
      waiting: initialUpdate ? new Worker("installed") : (null as Worker | null),
    });
    const serviceWorker = navigator.serviceWorker;
    Object.defineProperty(serviceWorker, "register", {
      value: () => {
        window.pwaTest.registrations++;
        return Promise.resolve(registration);
      },
    });
    window.pwaTest = {
      registrations: 0,
      prompts: 0,
      messages: 0,
      offer: () => {
        const event = new Event("beforeinstallprompt", { cancelable: true });
        Object.assign(event, {
          prompt: () => {
            window.pwaTest.prompts++;
            return Promise.resolve({ outcome: "accepted" });
          },
        });
        return !window.dispatchEvent(event);
      },
      installed: () => window.dispatchEvent(new Event("appinstalled")),
      worker: (step) => {
        switch (step) {
          case "first-waiting":
            registration.waiting = new Worker("installed");
            registration.dispatchEvent(new Event("updatefound"));
            break;
          case "active":
            registration.active = registration.waiting;
            if (registration.active) registration.active.state = "activated";
            registration.waiting = null;
            serviceWorker.dispatchEvent(new Event("controllerchange"));
            break;
          case "updating":
            registration.installing = new Worker("installing");
            registration.dispatchEvent(new Event("updatefound"));
            break;
          case "waiting": {
            const worker = registration.installing;
            if (!worker) throw new Error("Expected an installing worker");
            worker.state = "installed";
            registration.waiting = worker;
            registration.installing = null;
            worker.dispatchEvent(new Event("statechange"));
            break;
          }
          case "repeat":
            serviceWorker.dispatchEvent(new Event("controllerchange"));
            break;
        }
      },
    };
  }, initialUpdate);
}

async function worker(page: Page, step: WorkerStep) {
  await page.evaluate((step) => window.pwaTest.worker(step), step);
}

test("shows Install Milestones only for an available prompt and consumes it once", async ({
  page,
}) => {
  await setup(page);
  await mockPwa(page);
  await page.goto(board);
  const menu = page.getByRole("button", { name: "Casey Chen menu" });
  const install = page.getByRole("button", { name: "Install Milestones" });
  await menu.click();
  await expect(install).toHaveCount(0);
  expect(await page.evaluate(() => window.pwaTest.offer())).toBe(true);
  await expect(install).toBeVisible();
  await install.click();
  expect(await page.evaluate(() => window.pwaTest.prompts)).toBe(1);
  await menu.click();
  await expect(install).toHaveCount(0);

  await page.evaluate(() => window.pwaTest.offer());
  await expect(install).toBeVisible();
  await page.evaluate(() => window.pwaTest.installed());
  await expect(install).toHaveCount(0);
  expect(await page.evaluate(() => window.pwaTest.prompts)).toBe(1);
});

test("ignores first installation and preserves a draft when an update waits", async ({ page }) => {
  const server = await setup(page);
  await mockPwa(page);
  await page.goto(board);
  await page.getByRole("button", { name: task.title, exact: true }).click();
  const details = page.getByRole("dialog", { name: "Task Details" });
  const title = details.getByLabel("Task title");
  const update = page.getByText(notice, { exact: false });
  await title.fill("Unsaved Schedule Draft");
  await worker(page, "first-waiting");
  await expect(update).toHaveCount(0);
  await worker(page, "active");
  await worker(page, "updating");
  await expect(update).toHaveCount(0);
  await worker(page, "waiting");
  await expect(update).toHaveCount(1);
  await expect(update).toContainText("Save your changes");
  await expect(title).toHaveValue("Unsaved Schedule Draft");
  await expect(title).toBeFocused();
  await expect(page).toHaveURL(/\/views\/01994860-38b2-7123-8316-78234be12241$/);
  expect(await page.evaluate(() => window.pwaTest.messages)).toBe(0);
  expect(server.statusWrites).toEqual([]);

  await details.getByRole("button", { name: "Close Task Details" }).click();
  await page.getByRole("button", { name: "Dismiss update notice" }).click();
  await worker(page, "repeat");
  await expect(update).toHaveCount(0);
  await worker(page, "updating");
  await worker(page, "waiting");
  await expect(update).toHaveCount(1);
});

test("offers an update already waiting when the browser opens Milestones", async ({ page }) => {
  await setup(page);
  await mockPwa(page, true);
  await page.goto(board);
  await expect(page.getByRole("status").filter({ hasText: notice })).toBeVisible();
  await expect(page.getByRole("button", { name: "Dismiss update notice" })).toBeEnabled();
});

test("ignores install and update events in the native workspace", async ({ page }) => {
  await page.addInitScript(() => Object.defineProperty(window, "isTauri", { value: true }));
  await mockPwa(page, true);
  await page.goto("/#/goals");
  await expect(page.getByRole("button", { name: "New Goal" })).toBeVisible();
  expect(await page.evaluate(() => window.pwaTest.offer())).toBe(false);
  await expect(page.getByRole("button", { name: "Install Milestones" })).toHaveCount(0);
  await expect(page.getByText(notice, { exact: false })).toHaveCount(0);
  expect(await page.evaluate(() => window.pwaTest.registrations)).toBe(0);
});

test("retains an install prompt supplied before the sign-in screen is ready", async ({ page }) => {
  await mockPwa(page);
  const session = Promise.withResolvers<void>();
  await page.route("**/web/api/auth/me", async (route) => {
    await session.promise;
    await route.fulfill({ status: 401 });
  });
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
  try {
    await page.goto("/");
    await expect(page.getByText("Checking your session…")).toBeVisible();
    expect(await page.evaluate(() => window.pwaTest.offer())).toBe(true);
  } finally {
    session.resolve();
  }
  await expect(page.getByRole("heading", { name: "Sign In" })).toBeVisible();
  await page.getByRole("button", { name: "Install Milestones" }).click();
  expect(await page.evaluate(() => window.pwaTest.prompts)).toBe(1);
});
