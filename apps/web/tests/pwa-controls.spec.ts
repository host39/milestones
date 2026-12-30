import { expect, type Page } from "@playwright/test";
import { projectUrl, setup, task } from "./fixtures/order";
import { test } from "./fixtures/test";
import { viewIds } from "./fixtures/views";

type Release = "this" | "next";
type Fixture = {
  offer: () => boolean;
  installed: () => void;
  release: (release: Release) => void;
  registrations: number;
  prompts: number;
};

declare global {
  interface Window {
    pwaTest: Fixture;
  }
}

const board = `${projectUrl}/${viewIds.board}`;
const notice = "A new version is ready.";

async function mockPwa(page: Page) {
  await page.addInitScript(() => {
    const serviceWorker = navigator.serviceWorker;
    Object.defineProperty(serviceWorker, "register", {
      value: () => {
        window.pwaTest.registrations++;
        return Promise.resolve(new EventTarget());
      },
    });
    window.pwaTest = {
      registrations: 0,
      prompts: 0,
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
      // The worker names the scripts of the release that it saved.
      release: (release) => {
        const script = document.querySelector("script[src]")?.getAttribute("src");
        const entries = [release === "this" ? script : "/static/js/index.0123456789.js"];
        const data = { type: "release", entries };
        serviceWorker.dispatchEvent(new MessageEvent("message", { data }));
      },
    };
  });
}

async function announce(page: Page, release: Release) {
  await page.evaluate((release) => window.pwaTest.release(release), release);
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

test("ignores its own release and preserves a draft when another one is ready", async ({
  page,
}) => {
  const server = await setup(page);
  await mockPwa(page);
  await page.goto(board);
  await page.getByRole("button", { name: task.title, exact: true }).click();
  const details = page.getByRole("dialog", { name: "Task Details" });
  const title = details.getByLabel("Task title");
  const update = page.getByText(notice, { exact: false });
  await title.fill("Unsaved Schedule Draft");
  await announce(page, "this");
  await expect(update).toHaveCount(0);
  await announce(page, "next");
  await expect(update).toHaveCount(1);
  await expect(update).toContainText("Save your changes");
  await expect(title).toHaveValue("Unsaved Schedule Draft");
  await expect(title).toBeFocused();
  await expect(page).toHaveURL(/\/views\/01994860-38b2-7123-8316-78234be12241$/);
  expect(server.statusWrites).toEqual([]);

  await details.getByRole("button", { name: "Close Task Details" }).click();
  await page.getByRole("button", { name: "Later" }).click();
  await expect(update).toHaveCount(0);
});

test("reloads into the new release", async ({ page }) => {
  await setup(page);
  await mockPwa(page);
  await page.goto(board);
  await announce(page, "next");
  await page.getByRole("button", { name: "Reload" }).click();
  await expect(page.getByText(notice, { exact: false })).toHaveCount(0);
  await expect(page.getByRole("button", { name: task.title, exact: true })).toBeVisible();
});

test("ignores install and update events in the native workspace", async ({ page }) => {
  await page.addInitScript(() => Object.defineProperty(window, "isTauri", { value: true }));
  await mockPwa(page);
  await page.goto("/#/goals");
  await expect(page.getByRole("button", { name: "New Goal" })).toBeVisible();
  expect(await page.evaluate(() => window.pwaTest.offer())).toBe(false);
  await announce(page, "next");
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
