import AxeBuilder from "@axe-core/playwright";
import { expect, type Page } from "@playwright/test";
import { setup } from "./fixtures/order";
import { test } from "./fixtures/test";

const account = "01994860-38b2-7123-8316-78234be12230";
const memory = `milestones.encryption.${account}`;
const other = "milestones.encryption.01994860-38b2-7123-8316-78234be12299";
const passphrase = "correct horse battery staple";

const menu = (page: Page) => page.getByRole("button", { name: "Casey Chen menu" });

/** Keeps the vault that the page creates. Nothing of the account can be encrypted. */
async function encryption(page: Page) {
  await setup(page);
  const server = {
    encrypted: false,
    vault: undefined as { slots: object[] } | undefined,
    sent: [] as string[],
  };
  page.on("request", (request) => server.sent.push(request.postData() ?? ""));
  await page.route("**/web/api/v1/sealed", (route) =>
    route.request().method() === "GET"
      ? route.fulfill({ json: { data: { available: true, encrypted: server.encrypted } } })
      : route.abort()
  );
  await page.route("**/web/api/v1/sealed/**", (route) => route.abort());
  await page.route("**/web/api/auth/vault/next", (route) =>
    route.fulfill({ json: { data: { epoch: 1 } } })
  );
  await page.route("**/web/api/auth/vault", (route) => {
    const request = route.request();
    if (request.method() === "POST") {
      const at = "2026-03-25T00:00:00Z";
      const vault = request.postDataJSON();
      const slots = vault.slots.map((slot: object) => ({ ...slot, stale: false, createdAt: at }));
      server.vault = { ...vault, slots, createdAt: at, updatedAt: at };
    }
    return server.vault
      ? route.fulfill({ json: { data: server.vault } })
      : route.fulfill({ status: 404, json: { error: "Not found", code: "VAULT_NOT_FOUND" } });
  });
  await page.route("**/web/api/auth/vault/retired", (route) =>
    route.fulfill({ json: { items: [], total: 0 } })
  );
  await page.route("**/web/api/auth/sharing", (route) =>
    route.request().method() === "PUT"
      ? route.fulfill({ json: { data: { revision: 1 } } })
      : route.fulfill({ status: 404, json: { error: "Not found", code: "SHARING_NOT_FOUND" } })
  );
  return server;
}

async function openSettings(page: Page) {
  await page.goto("/");
  await menu(page).click();
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("button", { name: "Encryption", exact: true }).click();
  return page.getByRole("dialog", { name: "Encryption" });
}

/** Creates the key and answers its recovery key. The server then goes away. */
async function createKey(page: Page) {
  const dialog = await openSettings(page);
  await expect(dialog).toContainText("If you lose every way to unlock, your data is gone.");
  await expect(dialog.getByRole("list")).toContainText("Server backups");
  await dialog.getByRole("button", { name: "Continue" }).click();
  await dialog.getByLabel("Unlock with").selectOption("passphrase");
  await dialog.getByLabel("New Passphrase").fill(passphrase);
  await dialog.getByRole("button", { name: "Next" }).click();
  const recovery = (await dialog.locator("output").innerText()).trim();
  const ending = dialog.getByLabel("Last 4 Characters of Your Recovery Key");
  const action = dialog.getByRole("button", { name: "Turn On Encryption" });
  await ending.fill("....");
  await action.click();
  expect(await ending.evaluate((input: HTMLInputElement) => input.validationMessage)).toBe(
    "Type the end of the key above."
  );
  await ending.fill(recovery.slice(-4));
  await action.click();
  await expect(dialog).toContainText("Encryption was interrupted");
  return { dialog, recovery };
}

test("turning on needs a saved recovery key and continues after an interruption", async ({
  page,
}) => {
  const server = await encryption(page);
  const { dialog, recovery } = await createKey(page);
  expect(server.vault?.slots).toHaveLength(2);
  for (const secret of [passphrase, recovery])
    expect(server.sent.some((body) => body.includes(secret))).toBe(false);

  await dialog.getByLabel("Passphrase").fill("not the right passphrase");
  await dialog.getByRole("button", { name: "Unlock", exact: true }).click();
  await expect(dialog.getByRole("alert")).toHaveText(
    "That didn’t unlock your data. Check it and try again."
  );
  await dialog.getByLabel("Passphrase").fill(passphrase);
  await dialog.getByRole("button", { name: "Unlock", exact: true }).click();
  await expect(dialog.getByRole("button", { name: "Finish Turning On" })).toBeVisible();
  await expect(dialog.getByRole("button", { name: "Leave Encryption Off" })).toBeVisible();
});

test("an encrypted account shows nothing until it is unlocked", async ({ page }) => {
  const server = await encryption(page);
  const { recovery } = await createKey(page);
  server.encrypted = true;
  await page.route(/\/web\/api\/v1\/(?!sealed)/, (route) =>
    route.fulfill({
      status: 409,
      json: { error: "The account is encrypted.", code: "ACCOUNT_ENCRYPTED" },
    })
  );
  await page.goto("/");
  await page.reload();
  await expect(page.getByRole("heading", { name: "Unlock Your Data" })).toBeVisible();
  await expect(menu(page)).toHaveCount(0);
  await expect(page.getByLabel("Stay Unlocked in This Browser")).not.toBeChecked();
  const { violations } = await new AxeBuilder({ page }).analyze();
  expect(violations).toEqual([]);

  await page.getByRole("button", { name: "Use Your Recovery Key" }).click();
  const typo = (recovery.startsWith("2") ? "3" : "2") + recovery.slice(1);
  await page.getByLabel("Recovery Key", { exact: true }).fill(typo);
  await page.getByRole("button", { name: "Unlock", exact: true }).click();
  await expect(page.getByRole("alert")).toHaveText(
    "The recovery key has a typo. Check it and try again."
  );
});

test("a server that says encryption is off while unlocking gets nothing", async ({ page }) => {
  const server = await encryption(page);
  await createKey(page);
  let asked = 0;
  await page.route("**/web/api/v1/sealed", (route) =>
    route.fulfill({ json: { data: { available: true, encrypted: asked++ === 0 } } })
  );
  await page.evaluate(
    (key) => localStorage.setItem(key, JSON.stringify({ username: "casey" })),
    memory
  );
  await page.reload();
  await expect(page.getByRole("heading", { name: "Unlock Your Data" })).toBeVisible();
  const planning: string[] = [];
  page.on("request", (request) => {
    const path = new URL(request.url()).pathname;
    if (/\/web\/api\/v1\/(?!sealed)/.test(path)) planning.push(path);
  });
  await page.getByLabel("Passphrase").fill(passphrase);
  await page.getByRole("button", { name: "Unlock", exact: true }).click();
  await expect(page.getByRole("heading", { name: "Encryption Is Off" })).toBeVisible();
  await expect(menu(page)).toHaveCount(0);
  expect(server.vault).toBeDefined();
  expect(planning).toEqual([]);
});

for (const { name, key, username, typed } of [
  { name: "the account", key: memory, username: "someone" },
  { name: "its username under another ID", key: other, username: "casey" },
  { name: "the name that was typed", key: other, username: "morgan", typed: "morgan" },
])
  test(`a server that says encryption is off has to be confirmed for ${name}`, async ({ page }) => {
    await encryption(page);
    await page.addInitScript(
      ({ key, username, typed }) => {
        if (!sessionStorage.getItem("seeded")) {
          localStorage.setItem(key, JSON.stringify({ username }));
          if (typed) localStorage.setItem("milestones.sign-in", typed);
        }
        sessionStorage.setItem("seeded", "yes");
      },
      { key, username, typed }
    );
    await page.goto("/");
    await expect(page.getByRole("heading", { name: "Encryption Is Off" })).toBeVisible();
    await expect(menu(page)).toHaveCount(0);
    await page.getByRole("button", { name: "I Turned It Off" }).click();
    await expect(menu(page)).toBeVisible();
    await page.reload();
    await expect(menu(page)).toBeVisible();
  });
