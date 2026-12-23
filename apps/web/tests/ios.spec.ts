import AxeBuilder from "@axe-core/playwright";
import { expect, type Page, test } from "@playwright/test";

// A simulated bridge exercises the bundled page. `apps/ipa/src/hosted.rs` decides what opens.
async function open(page: Page, saved: string | null, path = "/") {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.clock.install();
  await page.addInitScript((server) => {
    const opened: unknown[] = [];
    const core = {
      async invoke(name: string, args?: { address: string }) {
        if (name === "server") return server;
        opened.push(args?.address);
      },
    };
    Object.assign(window, {
      isTauri: true,
      __MILESTONES_IOS__: true,
      __TAURI__: { core },
      opened,
    });
  }, saved);
  await page.goto(path);
}

const opened = (page: Page) =>
  page.evaluate(() => (window as never as { opened: string[] }).opened);

test("the iOS app asks for a server and completes the address", async ({ page }) => {
  await open(page, null);
  const address = page.getByLabel("Server URL");
  await address.fill("http://planner.example.com");
  await page.getByRole("button", { name: "Connect" }).click();
  await expect(page.getByRole("alert")).toHaveText("Enter an HTTPS address.");
  expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);

  await address.fill(" planner.example.com/projects ");
  await page.getByRole("button", { name: "Connect" }).click();
  await expect(page.getByRole("status")).toHaveText("Opening https://planner.example.com…");
  expect(await opened(page)).toEqual(["https://planner.example.com"]);
});

test("the iOS app opens the last server and explains when it does not answer", async ({ page }) => {
  await open(page, "https://planner.example.com");
  await expect(page.getByRole("status")).toHaveText("Opening https://planner.example.com…");
  await page.clock.runFor(16_000);
  await expect(page.getByRole("alert")).toContainText("https://planner.example.com doesn’t answer");
  await page.getByRole("button", { name: "Connect" }).click();
  await expect(page.getByRole("status")).toBeVisible();
  expect(await opened(page)).toHaveLength(2);
});

test("the iOS app waits when the person came to change the server", async ({ page }) => {
  await open(page, "https://planner.example.com", "/?choose");
  await expect(page.getByLabel("Server URL")).toHaveValue("https://planner.example.com");
  expect(await opened(page)).toEqual([]);
});

test("the Web UI offers another server only in the iOS app", async ({ page }) => {
  const change = page.getByRole("button", { name: "Change Server" });
  await page.route("**/web/api/**", (route) => route.abort());
  await page.goto("/");
  await expect(page.getByRole("button", { name: "Try Again" })).toBeVisible();
  await expect(change).toHaveCount(0);
  await page.addInitScript(() => Object.assign(window, { __MILESTONES_IOS__: true }));
  await page.reload();
  await expect(change).toBeVisible();
});
