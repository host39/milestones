import { readFile } from "node:fs/promises";
import AxeBuilder from "@axe-core/playwright";
import { expect, type Page } from "@playwright/test";
import { test, unshared } from "./fixtures/test";
import { account, encryption, user } from "./fixtures/vault";

test.use({ deviceFixture: false });

test.describe.configure({ timeout: 90000 });

const passphrase = "correct horse battery staple";

const menu = (page: Page) => page.getByRole("button", { name: "Casey Chen menu" });

/** Read only counts, never key material. A lease is metadata, not a cached record. */
function cacheCounts(page: Page) {
  return page.evaluate(async () => {
    async function count(database: string, store: string, field: string) {
      return new Promise<number>((resolve, reject) => {
        const request = indexedDB.open(database);
        request.onerror = () => reject(request.error);
        request.onsuccess = () => {
          const db = request.result;
          const rows = db.transaction(store).objectStore(store).getAll();
          rows.onerror = () => reject(rows.error);
          rows.onsuccess = () => resolve(rows.result.filter((row) => row[field]).length);
          db.close();
        };
      });
    }
    return Promise.all([
      count("rsauth-kept", "kept", "sealed"),
      count("milestones-sealed", "records", "record"),
    ]);
  });
}

function sealedSpaces(page: Page) {
  return page.waitForResponse(
    (response) => response.url().endsWith("/web/api/v1/sealed/spaces") && response.ok(),
    { timeout: 30000 }
  );
}

async function opened(page: Page) {
  const server = await encryption(page);
  await Promise.all([
    page.waitForResponse(
      (response) =>
        response.url().endsWith("/web/api/auth/vault") &&
        response.request().method() === "POST" &&
        response.ok(),
      { timeout: 30000 }
    ),
    sealedSpaces(page),
    page.goto("/"),
  ]);
  await expect(menu(page)).toBeVisible({ timeout: 15000 });
  expect(server.vault?.slots.map((slot) => slot.kind)).toEqual(["server"]);
  await createProject(page, "Rhubarb shed");
  await Promise.all([sealedSpaces(page), page.reload()]);
  await expect(menu(page)).toBeVisible({ timeout: 15000 });
  await expect.poll(() => cacheCounts(page)).toEqual([1, server.records.size]);
  expect(server.records.size).toBeGreaterThan(0);
  return server.records.size;
}

test("reloading reads only changes since the saved group checkpoint", async ({ page }) => {
  const server = await encryption(page);
  const removed = { id: "01994860-38b2-7123-8316-78234be12245", position: 1 };
  server.removedGroup = removed;
  const readGroups = () =>
    page.waitForResponse(
      (response) =>
        response.request().method() === "GET" &&
        new URL(response.url()).pathname === "/web/api/auth/sharing/groups"
    );

  const [initial] = await Promise.all([readGroups(), page.goto("/")]);
  expect(initial.ok()).toBe(true);
  expect(new URL(initial.url()).searchParams.get("since")).toBe("0");
  expect(await initial.json()).toMatchObject({
    data: { position: removed.position, gone: [removed.id] },
  });
  await expect.poll(async () => (await cacheCounts(page))[0]).toBe(1);

  const [reopened] = await Promise.all([readGroups(), page.reload()]);
  expect(reopened.ok()).toBe(true);
  expect(new URL(reopened.url()).searchParams.get("since")).toBe(String(removed.position));
  expect(await reopened.json()).toMatchObject({
    data: { position: removed.position, groups: [], gone: [] },
  });
  await expect(menu(page)).toBeVisible({ timeout: 15000 });
});

for (const restart of [false, true]) {
  test(`session expiry forgets the key and offers to clear cached records ${restart ? "on reload" : "on focus"}`, async ({
    page,
  }) => {
    const records = await opened(page);
    await page.route("**/web/api/auth/me", (route) => route.fulfill({ status: 401 }));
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
    await Promise.all([
      page.waitForResponse(
        (response) => response.url().endsWith("/web/api/auth/me") && response.status() === 401,
        { timeout: 30000 }
      ),
      restart ? page.reload() : page.evaluate(() => window.dispatchEvent(new Event("focus"))),
    ]);
    await expect(page.getByRole("heading", { name: "Sign In" })).toBeVisible();
    expect(await cacheCounts(page)).toEqual([0, records]);
    await page.getByRole("button", { name: "Clear Encrypted Cache" }).click();
    await expect.poll(() => cacheCounts(page)).toEqual([0, 0]);
  });
}

test("a network error checking the session leaves the encrypted cache intact", async ({ page }) => {
  const records = await opened(page);
  await page.route("**/web/api/auth/me", (route) => route.abort("internetdisconnected"));
  await Promise.all([
    page.waitForEvent("requestfailed", {
      predicate: (request) => request.url().endsWith("/web/api/auth/me"),
      timeout: 30000,
    }),
    page.reload(),
  ]);
  await expect(page.getByRole("alert")).toContainText("sign-in service");
  expect(await cacheCounts(page)).toEqual([1, records]);
});

test("sign-out forgets local key and records before an unreachable logout request", async ({
  page,
}) => {
  await opened(page);
  await menu(page).click();
  const release = Promise.withResolvers<void>();
  const logout = "**/web/api/auth/logout";
  await page.route("**/web/api/auth/vault/open", (route) => route.abort("internetdisconnected"));
  await page.route(logout, async (route) => {
    await release.promise;
    await route.abort("internetdisconnected");
  });
  try {
    await Promise.all([
      page.waitForRequest(logout),
      page.getByRole("button", { name: "Sign Out" }).click(),
    ]);
    expect(await cacheCounts(page)).toEqual([0, 0]);
  } finally {
    release.resolve();
  }
  await expect(page.getByRole("alert").filter({ hasText: "sign-out" })).toBeVisible({
    timeout: 15000,
  });
  expect(await cacheCounts(page)).toEqual([0, 0]);
});

test("a clock warning can be dismissed without blocking planning", async ({ page }) => {
  await encryption(page);
  await page.route("**/web/api/auth/me", (route) =>
    route.fulfill({
      headers: { Date: new Date(Date.now() - 3_600_000).toUTCString() },
      json: { data: user },
    })
  );
  await page.goto("/");
  const notice = page.getByText(/Your device clock differs/);
  await expect(notice).toBeVisible();
  await page.getByRole("button", { name: "Dismiss", exact: true }).click();
  await expect(notice).toHaveCount(0);
  await expect(menu(page)).toBeVisible({ timeout: 15000 });
});

async function openSettings(page: Page) {
  await menu(page).click();
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("button", { name: "Encryption", exact: true }).click();
  return page.getByRole("dialog", { name: "Data Encryption" });
}

async function makePrivate(page: Page, interrupt = false) {
  if (page.url() === "about:blank") await page.goto("/");
  const dialog = await openSettings(page);
  await dialog.getByRole("button", { name: "Enable end-to-end encryption" }).click();
  await dialog.getByLabel("Unlock with").selectOption("passphrase");
  await dialog.getByLabel("New Passphrase").fill(passphrase);
  await dialog.getByRole("button", { name: "Next" }).click();
  const recovery = (await dialog.locator("output").innerText()).trim();
  const ending = dialog.getByLabel("Last 4 Characters of Your Recovery Key");
  const action = dialog.getByRole("button", { name: "Enable end-to-end encryption" });
  await ending.fill("....");
  await action.click();
  expect(await ending.evaluate((input: HTMLInputElement) => input.validationMessage)).toBe(
    "Type the end of the key above."
  );
  await ending.fill(recovery.slice(-4));
  if (interrupt) {
    await page.route(
      "**/web/api/auth/vault/rotate",
      (route) => route.abort("internetdisconnected"),
      { times: 1 }
    );
    await action.click();
    await expect(dialog.getByRole("alert")).toContainText("Can’t reach the server", {
      timeout: 20000,
    });
  }
  await action.click();
  await expect(dialog.getByText("End-to-end encryption is enabled.")).toBeVisible({
    timeout: 45000,
  });
  return { dialog, recovery };
}

async function createProject(page: Page, title: string) {
  await page.getByRole("button", { name: "New", exact: true }).click();
  await page.getByText("New Project", { exact: true }).click();
  await page.getByLabel("Project Name").fill(title);
  await page.getByRole("button", { name: "Create Project", exact: true }).click();
  await expect(page.getByRole("heading", { name: title })).toBeVisible({ timeout: 15000 });
}

test("end-to-end encryption requires a saved recovery key and retries an interrupted rotation", async ({
  page,
}) => {
  const server = await encryption(page);
  const { recovery } = await makePrivate(page, true);
  expect(server.vault?.slots).toHaveLength(2);
  for (const secret of [passphrase, recovery])
    expect(server.sent.some((body) => body.includes(secret))).toBe(false);
  await page.reload();
  await expect(menu(page)).toBeVisible({ timeout: 15000 });
  expect((await cacheCounts(page))[0]).toBe(1);
});

async function closeSettings(page: Page) {
  await page.getByRole("button", { name: "Close Data Encryption" }).click();
  await page.getByRole("button", { name: "Close Settings" }).click();
}

for (const hasSavedMethod of [false, true]) {
  test(`a browser handles a lost server key ${hasSavedMethod ? "with a saved passphrase" : "without another method"}`, async ({
    page,
    browser,
  }) => {
    const server = await encryption(page);
    await page.goto("/");
    await expect(menu(page)).toBeVisible({ timeout: 15000 });
    if (hasSavedMethod) {
      const { dialog } = await makePrivate(page);
      await dialog.getByRole("button", { name: "Allow the Server to Open My Data" }).click();
      await expect(
        dialog.getByRole("button", { name: "Enable end-to-end encryption" })
      ).toBeVisible();
      expect(server.vault?.slots.map(({ kind }) => kind).sort()).toEqual([
        "passphrase",
        "recovery_key",
        "server",
      ]);
    }
    const second = await browser.newContext({ serviceWorkers: "block" });
    try {
      const other = await second.newPage();
      await encryption(other, server);
      const at = "2026-03-25T00:00:00.000Z";
      await other.route("**/web/api/auth/vault", (route) => {
        if (route.request().method() !== "GET") return route.fallback();
        const header = server.vault;
        expect(header).toBeDefined();
        return route.fulfill({
          json: {
            data: {
              ...header,
              createdAt: at,
              updatedAt: at,
              slots: header?.slots.map((slot) => ({
                ...slot,
                stale: slot.kind === "server",
                createdAt: at,
                updatedAt: at,
              })),
            },
          },
        });
      });
      await other.route("**/web/api/auth/vault/open", (route) =>
        route.fulfill({
          status: 409,
          json: { error: "The server lost its vault key.", code: "SERVER_KEY_LOST" },
        })
      );
      const denied = other.waitForResponse(
        (response) =>
          response.url().endsWith("/web/api/auth/vault/open") && response.status() === 409
      );
      await other.goto("/");
      await denied;
      await expect(other.getByText(/The server lost its vault key/)).toBeVisible();
      await expect(menu(other)).toHaveCount(0);
      if (!hasSavedMethod) {
        await expect(other.getByRole("alert")).toContainText("ask your administrator");
        await expect(other.getByRole("button", { name: "Unlock", exact: true })).toHaveCount(0);
        return;
      }
      await other.getByLabel("Passphrase", { exact: true }).fill(passphrase);
      await Promise.all([
        sealedSpaces(other),
        other.getByRole("button", { name: "Unlock", exact: true }).click(),
      ]);
      await expect(menu(other)).toBeVisible({ timeout: 15000 });
      expect(server.sent.some((body) => body.includes(passphrase))).toBe(false);
    } finally {
      await second.close();
    }
  });
}

test("a private account shows nothing on another browser until unlocked", async ({
  page,
  browser,
}) => {
  const server = await encryption(page);
  const { recovery } = await makePrivate(page);
  const second = await browser.newContext({ serviceWorkers: "block" });
  const other = await second.newPage();
  try {
    await encryption(other, server);
    await other.goto("/");
    await expect(other.getByRole("heading", { name: "Unlock Your Data" })).toBeVisible({
      timeout: 15000,
    });
    await expect(menu(other)).toHaveCount(0);
    await expect(other.getByLabel("Stay Unlocked in This Browser")).toHaveCount(0);
    const { violations } = await new AxeBuilder({ page: other }).analyze();
    expect(violations).toEqual([]);

    await other.route("**/web/api/auth/sessions", (route) => {
      expect(route.request().headers()["x-milestones-owner"]).toBe(account);
      return route.fulfill({ json: { items: [], total: 0 } });
    });
    await other.getByRole("button", { name: "Active Sessions" }).click();
    const sessions = other.getByRole("dialog", { name: "Active Sessions" });
    await expect(sessions.getByText("No active sessions.")).toBeVisible();
    await sessions.getByRole("button", { name: "Close Active Sessions" }).click();
    await expect(other.getByRole("heading", { name: "Unlock Your Data" })).toBeVisible({
      timeout: 15000,
    });
    const wrong = "not the right passphrase";
    await other.getByLabel("Passphrase").fill(wrong);
    await other.getByRole("button", { name: "Unlock", exact: true }).click();
    await expect(other.getByRole("alert")).toHaveText(
      "That didn’t unlock your data. Check it and try again.",
      { timeout: 20_000 }
    );
    expect(server.sent.some((body) => body.includes(wrong))).toBe(false);
    await other.getByRole("button", { name: "Use Your Recovery Key" }).click();
    const typo = (recovery.startsWith("2") ? "3" : "2") + recovery.slice(1);
    await other.getByLabel("Recovery Key", { exact: true }).fill(typo);
    await other.getByRole("button", { name: "Unlock", exact: true }).click();
    await expect(other.getByRole("alert")).toHaveText(
      "The recovery key has a typo. Check it and try again."
    );
    await other.getByLabel("Recovery Key", { exact: true }).fill(recovery);
    await other.getByRole("button", { name: "Unlock", exact: true }).click();
    await expect(menu(other)).toBeVisible({ timeout: 15000 });
  } finally {
    await second.close();
  }
});

test("an earlier server slot cannot reopen a browser that saw private access", async ({ page }) => {
  const server = await encryption(page);
  await page.goto("/");
  await expect(menu(page)).toBeVisible({ timeout: 15000 });
  const earlier = server.vault;
  await makePrivate(page);
  server.vault = earlier;
  const planning: string[] = [];
  page.on("request", (request) => {
    const path = new URL(request.url()).pathname;
    if (path.includes("/auth/vault/open") || path.includes("/api/v1/")) planning.push(path);
  });
  await page.reload();
  await expect(page.getByRole("alert")).toContainText("older key", { timeout: 15000 });
  await expect(menu(page)).toHaveCount(0);
  expect(planning).toEqual([]);
});

for (const mode of [
  "the same account",
  "a new account ID",
  "the typed name",
  "starting over",
] as const) {
  test(`a missing private vault blocks automatic setup for ${mode}`, async ({ page }) => {
    const server = await encryption(page);
    if (mode === "the typed name")
      await page.addInitScript(() => localStorage.setItem("milestones.vault.sign-in", "morgan"));
    await makePrivate(page);
    const vault = server.loseVault(mode === "starting over");
    if (mode === "a new account ID" || mode === "the typed name") {
      const changed = {
        ...user,
        id: "01994860-38b2-7123-8316-78234be12299",
        username: mode === "the typed name" ? "changed" : user.username,
      };
      await page.route("**/web/api/auth/me", (route) => route.fulfill({ json: { data: changed } }));
    }
    await page.reload();
    if (mode === "starting over") {
      await expect(page.getByRole("heading", { name: "This Account Started Over" })).toBeVisible({
        timeout: 15000,
      });
      expect(server.vault).toBeUndefined();
      await page.getByRole("button", { name: "Open the New Vault" }).click();
      await expect(menu(page)).toBeVisible({ timeout: 15000 });
      expect(server.vault?.kid).toBeDefined();
      expect(server.vault?.kid).not.toBe(vault.kid);
    } else {
      await expect(page.getByRole("alert")).toContainText("could not be verified", {
        timeout: 15000,
      });
      await expect(menu(page)).toHaveCount(0);
      expect(server.vault).toBeUndefined();
    }
  });
}

test("Replace Key says that the sharing code changes before creating a new key", async ({
  page,
}) => {
  await encryption(page);
  const { dialog } = await makePrivate(page);
  await dialog.getByRole("button", { name: "Replace Key" }).click();
  await expect(dialog).toContainText("Your sharing code changes.");
  await expect(dialog).toContainText("Everybody you share with has to compare it with you again.");
  await expect(dialog.getByLabel("Unlock with")).toBeVisible();
  await expect(dialog.locator("output")).toHaveCount(0);

  const at = "2026-03-25T00:00:00Z";
  const current = {
    id: "01994860-38b2-7123-8316-78234be12290",
    current: true,
    methods: ["password"],
    assurance: "aal1",
    userAgent: "This browser",
    createdAt: at,
    lastUsedAt: at,
    expiresAt: "2027-01-01T00:00:00Z",
  };
  const lost = {
    ...current,
    id: "01994860-38b2-7123-8316-78234be12291",
    current: false,
    userAgent: "Lost phone",
  };
  let ended = 0;
  await page.route("**/web/api/auth/sessions", (route) => {
    const items = ended ? [current] : [current, lost];
    return route.fulfill({ json: { items, total: items.length } });
  });
  await page.route("**/web/api/auth/sessions/revoke-others", (route) => {
    const request = route.request();
    expect(request.method()).toBe("POST");
    expect(request.headers()["x-milestones-owner"]).toBe(account);
    expect(request.headers()["x-milestones-csrf"]).toBe("1");
    ended++;
    return route.fulfill({ status: 204 });
  });
  const button = (name: string) => dialog.getByRole("button", { name, exact: true });
  await button("Review and End Sessions").click();
  await expect(dialog.getByText("Lost phone")).toBeVisible();
  await button("End Other Sessions").click();
  await button("Cancel").click();
  expect(ended).toBe(0);
  await button("End Other Sessions").click();
  await button("Confirm End Other Sessions").click();
  await expect(dialog.getByText("Other sessions ended.")).toBeVisible();
  await expect(dialog.getByText("Lost phone")).toHaveCount(0);
  await expect(dialog.getByText("This browser")).toBeVisible();
  await button("Back to Key Replacement").click();
  await expect(dialog.getByLabel("Unlock with")).toBeVisible();
  await expect(dialog.locator("output")).toHaveCount(0);
  expect(ended).toBe(1);
});

test("Encryption settings shows when no files from deleted goals are available", async ({
  page,
}) => {
  await encryption(page);
  await page.goto("/");
  const dialog = await openSettings(page);
  await dialog.getByRole("button", { name: "Files From Deleted Goals" }).click();
  await expect(dialog).toContainText("No files from deleted goals are available.");
  await expect(dialog.getByRole("button", { name: "Download a Copy" })).toHaveCount(0);
  await dialog.getByRole("button", { name: "Back", exact: true }).click();
  await expect(dialog.getByRole("button", { name: "Files From Deleted Goals" })).toBeVisible();
});

test("an unavailable invitation inbox does not block encrypted planning", async ({ page }) => {
  const server = await encryption(page);
  await page.route("**/web/api/v1/sealed/invitations", (route) => route.fulfill({ status: 503 }));
  await page.goto("/");
  await createProject(page, "Rhubarb shed");
  expect(server.records.size).toBeGreaterThan(0);
});

async function unlock(device: Page, recovery: string, projects: string[]) {
  await device.goto("/");
  await device.getByRole("button", { name: "Use Your Recovery Key" }).click();
  await device.getByLabel("Recovery Key", { exact: true }).fill(recovery);
  await device.getByRole("button", { name: "Unlock", exact: true }).click();
  await showProjects(device, projects);
}

async function showProjects(device: Page, projects: string[]) {
  const section = device.getByRole("button", { name: /^(Expand|Collapse) No Goal$/ });
  await expect(section).toBeVisible({ timeout: 15000 });
  if (await device.getByRole("button", { name: "Expand No Goal" }).isVisible()) {
    await section.click();
  }
  for (const name of projects) await expect(device.getByRole("link", { name })).toBeVisible();
}

test("two browsers reload every project after server access reopens and closes", async ({
  page,
  browser,
}) => {
  test.setTimeout(150000);
  const server = await encryption(page);
  const second = await browser.newContext({ serviceWorkers: "block" });
  const other = await second.newPage();
  await unshared(other);
  await encryption(other, server);
  try {
    const first = await makePrivate(page);
    await closeSettings(page);
    await createProject(page, "Rhubarb shed");
    await page.getByRole("link", { name: "Home", exact: true }).click();
    await createProject(page, "Apple orchard");
    const projects = ["Rhubarb shed", "Apple orchard"];
    await unlock(other, first.recovery, projects);
    expect((await cacheCounts(other))[1]).toBeGreaterThan(1);
    const dialog = await openSettings(page);
    await dialog.getByRole("button", { name: "Allow the Server to Open My Data" }).click();
    await expect(
      dialog.getByRole("button", { name: "Enable end-to-end encryption" })
    ).toBeVisible();
    await closeSettings(page);
    await other.reload();
    await showProjects(other, projects);
    const renewed = await makePrivate(page);
    await closeSettings(page);
    await page.getByRole("link", { name: "Home", exact: true }).click();
    await createProject(page, "Pond");
    await unlock(other, renewed.recovery, [...projects, "Pond"]);
    await page.goto("/");
    await showProjects(page, [...projects, "Pond"]);
    for (const title of [...projects, "Pond"])
      expect(server.sent.some((body) => body.includes(title))).toBe(false);
  } finally {
    await second.close();
  }
});

test("an encrypted project keeps its name out of the tab title", async ({ page }) => {
  await encryption(page);
  await page.goto("/");
  await createProject(page, "Rhubarb shed");
  await expect(page).toHaveTitle("Milestones");
});

async function cursors(page: Page) {
  await page.addInitScript(() => {
    Object.defineProperty(window, "showSaveFilePicker", { value: undefined });
    class Stream extends EventTarget {
      send = (event: Event) => {
        this.dispatchEvent(new MessageEvent("cursor", { data: (event as CustomEvent).detail }));
      };
      constructor() {
        super();
        window.addEventListener("test-cursor", this.send);
      }
      close() {
        window.removeEventListener("test-cursor", this.send);
      }
    }
    Object.defineProperty(window, "EventSource", { value: Stream });
  });
  return (detail: string) =>
    page.evaluate(
      (detail) => window.dispatchEvent(new CustomEvent("test-cursor", { detail })),
      detail
    );
}

test("reviewing an earlier private copy keeps it until explicit confirmation", async ({ page }) => {
  const server = await encryption(page);
  const restore = () => server.restore();
  const notify = await cursors(page);
  await page.goto("/");
  await createProject(page, "Rhubarb shed");
  await page.getByRole("link", { name: "Home", exact: true }).click();
  await notify("1");
  await expect.poll(async () => (await cacheCounts(page))[1]).toBeGreaterThan(1);
  const previous = await cacheCounts(page);
  restore();
  await notify("2");
  const button = (name: string) => page.getByRole("button", { name, exact: true });
  await button("Recover Earlier Copy").click();
  await expect(page.getByText("Anyone with this ZIP", { exact: false })).toBeVisible();
  await button("Keep Both for Now").click();
  expect(await cacheCounts(page)).toEqual(previous);
  await button("Recover Earlier Copy").click();
  const download = page.waitForEvent("download");
  await button("Download Earlier ZIP").click();
  const file = await download;
  expect(file.suggestedFilename()).toMatch(/^milestones-earlier-private-[\d-]+\.zip$/);
  expect((await readFile(await file.path())).includes("Rhubarb shed")).toBe(true);
  const accept = button("Keep Server Version");
  await expect(accept).toBeDisabled();
  expect(await cacheCounts(page)).toEqual(previous);
  await page.getByLabel("I checked the ZIP", { exact: false }).check();
  await accept.click();
  await expect(button("Recover Earlier Copy")).toHaveCount(0);
  await expect.poll(async () => (await cacheCounts(page))[1]).toBe(0);
  expect(server.sent.some((body) => body.includes("Rhubarb shed"))).toBe(false);
});

/** Compare the sealed records themselves. A tab may renew the lease on the metadata row. */
function cachedRecords(page: Page) {
  return page.evaluate(
    () =>
      new Promise<string[]>((resolve, reject) => {
        const request = indexedDB.open("milestones-sealed", 1);
        request.onerror = () => reject(request.error);
        request.onsuccess = () => {
          const db = request.result;
          const rows = db.transaction("records").objectStore("records").getAll();
          rows.onerror = () => reject(rows.error);
          rows.onsuccess = () => resolve(rows.result.flatMap((row) => row.record ?? []));
          db.close();
        };
      })
  );
}

test("two tabs show restored projects while one reviews the earlier copy", async ({
  page,
  context,
}) => {
  test.setTimeout(120_000);
  const server = await encryption(page);
  const other = await context.newPage();
  await encryption(other, server);
  const refresh = await cursors(page);
  const refreshOther = await cursors(other);
  await page.goto("/");
  const add = async (title: string) => {
    await createProject(page, title);
    await page.getByRole("link", { name: "Home", exact: true }).click();
  };
  await add("Rhubarb shed");
  const checkpoint = server.seq;
  await add("Apple orchard");
  const current = new Map(server.records);
  const position = server.seq;
  await add("Earlier pond");
  await refresh("1");
  await expect.poll(() => cachedRecords(page)).toHaveLength(server.records.size);
  const projects = ["Rhubarb shed", "Apple orchard"];
  await other.goto("/");
  await showProjects(other, [...projects, "Earlier pond"]);
  const previous = await cachedRecords(other);
  expect(previous).toHaveLength(server.records.size);

  // The restored history includes the first project and a subsequent write of the second.
  server.restoreSeq = checkpoint;
  server.seq = position;
  server.records.clear();
  for (const [key, row] of current) server.records.set(key, row);
  const review = (tab: Page) => tab.getByRole("button", { name: "Recover Earlier Copy" });
  await refresh("2");
  await review(page).click();
  await refreshOther("1");
  await review(other).click();
  await other.getByRole("button", { name: "Keep Both for Now" }).click();
  for (const tab of [page, other]) {
    await showProjects(tab, projects);
    await expect(tab.getByRole("link", { name: "Earlier pond" })).toHaveCount(0);
  }
  expect(await cachedRecords(page)).toEqual(previous);

  // Reading the current history again in the other tab must leave this review usable.
  await Promise.all([sealedSpaces(other), other.reload()]);
  await expect(menu(other)).toBeVisible({ timeout: 15000 });
  await showProjects(other, projects);
  await expect(review(other)).toBeVisible();
  const download = page.waitForEvent("download");
  await page.getByRole("button", { name: "Download Earlier ZIP" }).click();
  const zip = await download;
  expect((await readFile(await zip.path())).includes("Earlier pond")).toBe(true);
  await page.getByRole("button", { name: "Keep Both for Now" }).click();
  expect(await cachedRecords(other)).toEqual(previous);
});

test("the encrypted backup preview checks the file size before reading it", async ({ page }) => {
  await encryption(page);
  const connecting = page.waitForEvent("worker");
  await page.goto("/");
  const worker = await connecting;
  await worker.evaluate(() => {
    const size = Object.getOwnPropertyDescriptor(Blob.prototype, "size")?.get;
    const read = Blob.prototype.arrayBuffer;
    Object.defineProperty(File.prototype, "size", {
      get(this: File) {
        return this.name === "oversized.zip.age" ? 513 * 1024 * 1024 + 1 : size?.call(this);
      },
    });
    Object.defineProperty(File.prototype, "arrayBuffer", {
      value(this: File) {
        if (this.name === "oversized.zip.age") throw new Error("The backup file was read.");
        return read.call(this);
      },
    });
  });
  await menu(page).click();
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("button", { name: "Import Backup", exact: true }).click();
  await page.getByLabel("Backup File").setInputFiles({
    name: "oversized.zip.age",
    mimeType: "application/octet-stream",
    buffer: Buffer.alloc(1),
  });
  await page.getByLabel("Backup Password").fill("example key");
  await page.getByRole("button", { name: "Preview Backup", exact: true }).click();
  await expect(page.getByRole("alert").filter({ hasText: "512 MiB" })).toHaveText(
    "A device can handle backups of up to 512 MiB. Try exporting without attachments."
  );
});

test("an encrypted account writes and restores its backups on the device", async ({ page }) => {
  // The flow derives several password keys, including on slow browser workers.
  test.setTimeout(240_000);
  const server = await encryption(page);
  await page.addInitScript(() =>
    Object.defineProperty(window, "showSaveFilePicker", { value: undefined })
  );
  await page.goto("/");
  const button = (name: string) => page.getByRole("button", { name, exact: true });
  const addProject = async (title: string) => {
    await createProject(page, title);
    await page.getByRole("link", { name: "Home", exact: true }).click();
  };
  const openSettings = async () => {
    await menu(page).click();
    await button("Settings").click();
  };
  // Each step leads back to the settings.
  const finish = async () => {
    await button("Done").click();
    await button("Close Settings").click();
  };
  await addProject("Rhubarb shed");

  // The protected archive comes first, and a readable one has a warning.
  await openSettings();
  await button("Download Backup").click();
  const encrypt = page.getByLabel("Encrypt Download");
  await expect(encrypt).toBeChecked();
  await encrypt.uncheck();
  await expect(page.getByRole("alert")).toHaveText(
    "Anyone who gets this file can read everything in it."
  );
  await encrypt.check();
  await page.getByLabel("Backup Password").fill("example key");
  await page.getByLabel("Confirm Password").fill("example key");
  const { violations } = await new AxeBuilder({ page }).analyze();
  expect(violations).toEqual([]);
  const download = page.waitForEvent("download");
  await button("Download Encrypted ZIP").click();
  const saved = await download;
  expect(saved.suggestedFilename()).toMatch(/^milestones-backup-[\d-]+\.zip\.age$/);
  const buffer = await readFile(await saved.path());
  expect(buffer.includes("age-encryption.org/v1")).toBe(true);
  expect(buffer.includes("Rhubarb")).toBe(false);
  await finish();
  await addProject("Pond");

  await openSettings();
  await button("Import Backup").click();
  const file = { name: "backup.zip.age", mimeType: "application/octet-stream", buffer };
  await page.getByLabel("Backup File").setInputFiles(file);
  await page.getByLabel("Backup Password").fill("another key");
  await button("Preview Backup").click();
  await expect(page.getByRole("alert").filter({ hasText: "password is incorrect" })).toHaveText(
    "The password is incorrect or the encrypted backup is damaged.",
    { timeout: 60_000 }
  );
  await page.getByLabel("Backup Password").fill("example key");
  await button("Preview Backup").click();
  await button("Merge Backup").click();
  await expect(page.getByRole("alert").filter({ hasText: "overlaps" })).toHaveText(
    "The backup overlaps existing records. No records were imported.",
    { timeout: 60_000 }
  );
  await button("Done").click();

  await button("Import Backup").click();
  await page.getByLabel("Backup File").setInputFiles(file);
  await page.getByLabel("Backup Password").fill("example key");
  await button("Preview Backup").click();
  await page.getByLabel("Replace All Planning Data").check();
  await page.getByLabel("Type REPLACE to confirm").fill("REPLACE");
  const transfer = page.getByRole("progressbar", { name: "Saving encrypted changes" });
  const pending = Promise.withResolvers<void>();
  await page.route("**/web/api/v1/sealed/restore", async (route) => {
    await pending.promise;
    await route.fallback();
  });
  const restoring = page.waitForRequest("**/web/api/v1/sealed/restore", { timeout: 60_000 });
  try {
    await button("Replace Planning Data").click();
    await restoring;
    await expect(transfer).toBeVisible();
  } finally {
    pending.resolve();
  }
  await expect(page.getByText("Planning data replaced.")).toBeVisible();
  await expect(transfer).toHaveCount(0);
  await finish();
  await button("Expand No Goal").click();
  await expect(page.getByRole("link", { name: "Rhubarb shed" })).toBeVisible();
  await expect(page.getByText("Pond")).toHaveCount(0);
  for (const secret of ["Rhubarb", "Pond", "example key"])
    expect(server.sent.some((body) => body.includes(secret))).toBe(false);
});
