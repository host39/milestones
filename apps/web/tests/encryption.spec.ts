import { readFile } from "node:fs/promises";
import AxeBuilder from "@axe-core/playwright";
import { expect, type Page } from "@playwright/test";
import { setup } from "./fixtures/order";
import { test, unshared } from "./fixtures/test";

const account = "01994860-38b2-7123-8316-78234be12230";
const memory = `milestones.encryption.${account}`;
const other = "milestones.encryption.01994860-38b2-7123-8316-78234be12299";
const passphrase = "correct horse battery staple";

const menu = (page: Page) => page.getByRole("button", { name: "Casey Chen menu" });

/** Dummy cache entries let these session tests run without generating any keys. */
function cacheCounts(page: Page, seed = false) {
  return page.evaluate(
    ({ account, seed }) =>
      new Promise<number[]>((resolve, reject) => {
        const request = indexedDB.open("milestones-encryption", 1);
        request.onupgradeneeded = () => {
          request.result.createObjectStore("keys");
          request.result.createObjectStore("records");
        };
        request.onerror = () => reject(request.error);
        request.onsuccess = () => {
          const db = request.result;
          const tx = db.transaction(["keys", "records"], seed ? "readwrite" : "readonly");
          const keys = tx.objectStore("keys");
          const records = tx.objectStore("records");
          if (seed) {
            keys.put("saved", account);
            records.put({ seq: 1, record: "{}" }, [account, account, "project", account]);
          }
          const counts = [keys.count(), records.count()];
          tx.oncomplete = () => resolve(counts.map((count) => count.result));
          tx.onabort = () => reject(tx.error);
          db.close();
        };
      }),
    { account, seed }
  );
}

for (const restart of [false, true]) {
  test(`session expiry forgets the key and offers to clear cached records ${restart ? "on reload" : "on focus"}`, async ({
    page,
  }) => {
    await setup(page);
    await page.goto("/");
    await expect(menu(page)).toBeVisible();
    expect(await cacheCounts(page, true)).toEqual([1, 1]);
    await page.route("**/web/api/auth/me", (route) => route.fulfill({ status: 401 }));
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
    if (restart) await page.reload();
    else await page.evaluate(() => window.dispatchEvent(new Event("focus")));
    await expect(page.getByRole("heading", { name: "Sign In" })).toBeVisible();
    expect(await cacheCounts(page)).toEqual([0, 1]);
    await page.getByRole("button", { name: "Clear Encrypted Cache" }).click();
    await expect.poll(() => cacheCounts(page)).toEqual([0, 0]);
  });
}

test("a network error checking the session leaves the encrypted cache intact", async ({ page }) => {
  await setup(page);
  await page.goto("/");
  await expect(menu(page)).toBeVisible();
  await cacheCounts(page, true);
  await page.route("**/web/api/auth/me", (route) => route.abort("internetdisconnected"));
  await page.reload();
  await expect(page.getByRole("alert")).toContainText("sign-in service");
  expect(await cacheCounts(page)).toEqual([1, 1]);
});

test("sign-out forgets local key and records before an unreachable logout request", async ({
  page,
}) => {
  await setup(page);
  await page.goto("/");
  await menu(page).click();
  await cacheCounts(page, true);
  const release = Promise.withResolvers<void>();
  const logout = "**/web/api/auth/logout";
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
  await expect(page.getByRole("alert")).toContainText("sign-out");
  expect(await cacheCounts(page)).toEqual([0, 0]);
});

test("a clock warning can be dismissed without blocking planning", async ({ page }) => {
  await setup(page);
  await page.route("**/web/api/auth/me", (route) =>
    route.fulfill({
      headers: { Date: new Date(Date.now() - 3_600_000).toUTCString() },
      json: {
        data: {
          id: account,
          username: "casey",
          displayName: "Casey Chen",
          role: "administrator",
          pending: false,
          disabled: false,
          createdAt: "2026-03-25T00:00:00Z",
          updatedAt: "2026-03-25T00:00:00Z",
        },
      },
    })
  );
  await page.goto("/");
  const notice = page.getByText(/Your device clock differs/);
  await expect(notice).toBeVisible();
  await page.getByRole("button", { name: "Dismiss", exact: true }).click();
  await expect(notice).toHaveCount(0);
  await expect(menu(page)).toBeVisible();
});

/** Browsers of one account share the server, but each has its own keys and cache. */
async function encryption(
  page: Page,
  server = {
    encrypted: false,
    epoch: 1,
    vault: undefined as { slots: object[] } | undefined,
    sharing: undefined as object | undefined,
    plain: [] as object[],
    records: new Map<string, Change & { seq: number; fileId: null }>(),
    seq: 0,
    restoreSeq: undefined as number | undefined,
    sent: [] as string[],
  }
) {
  await setup(page);
  page.on("request", (request) => server.sent.push(request.postData() ?? ""));
  await page.route("**/web/api/v1/sealed", (route) =>
    route.request().method() === "GET"
      ? route.fulfill({ json: { data: { available: true, encrypted: server.encrypted } } })
      : route.abort()
  );
  await page.route("**/web/api/v1/sealed/**", (route) => route.abort());
  await page.route("**/web/api/auth/vault/next", (route) =>
    route.fulfill({ json: { data: { epoch: server.epoch } } })
  );
  await page.route("**/web/api/auth/vault/disable", (route) => {
    // The question before the end changes nothing.
    if (route.request().method() === "GET") return route.fulfill({ status: 204 });
    server.vault = undefined;
    server.sharing = undefined;
    server.epoch++;
    return route.fulfill({ status: 204 });
  });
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
  await page.route("**/web/api/auth/sharing/groups", (route) =>
    route.fulfill({ json: { items: [], total: 0 } })
  );
  await page.route("**/web/api/auth/sharing", (route) => {
    if (route.request().method() === "PUT") {
      const { revision, kid, publicKey, sealed, trust } = route.request().postDataJSON();
      server.sharing = { revision: revision + 1, kid, publicKey, sealed, trust };
      return route.fulfill({ json: { data: { revision: revision + 1 } } });
    }
    return server.sharing
      ? route.fulfill({ json: { data: server.sharing } })
      : route.fulfill({ status: 404, json: { error: "Not found", code: "SHARING_NOT_FOUND" } });
  });
  return server;
}

async function openSettings(page: Page) {
  await menu(page).click();
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("button", { name: "Encryption", exact: true }).click();
  return page.getByRole("dialog", { name: "Encryption" });
}

/** Creates the key and turns encryption on. Answers the recovery key. */
async function turnOn(page: Page) {
  await page.goto("/");
  const dialog = await openSettings(page);
  await expect(dialog).toContainText("If you lose every way to unlock, your data is gone.");
  await expect(dialog.getByRole("list")).toContainText("Backups on the server");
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
  return { dialog, recovery };
}

/** Creates the key and answers its recovery key. The server then goes away. */
async function createKey(page: Page) {
  const { dialog, recovery } = await turnOn(page);
  await expect(dialog).toContainText("Encryption was interrupted");
  return { dialog, recovery };
}

type Change = { kind: string; id: string; version: number; content: object; removed?: boolean };

/** Keeps the sealed records of the account. */
async function sealedRecords(page: Page, server: Awaited<ReturnType<typeof encryption>>) {
  const { records } = server;
  function save({ kind, id, version, content, removed = false }: Change) {
    const row = { kind, id, version, content, removed, fileId: null, seq: ++server.seq };
    records.set(`${kind} ${id}`, row);
  }
  await page.route("**/web/api/v1/sealed/**", (route) => {
    const request = route.request();
    const path = new URL(request.url()).pathname.split("/sealed/")[1];
    const owner = { id: account, name: "Casey Chen", username: "casey" };
    const restored = server.restoreSeq !== undefined;
    const space = {
      id: account,
      owner,
      target: null,
      role: "owner",
      seq: server.seq,
      history: restored ? "01994860-38b2-7123-8316-78234be12244" : account,
      previousHistory: restored ? account : null,
      restoreSeq: server.restoreSeq ?? 0,
      members: [],
    };
    switch (path) {
      case "plain":
        return route.fulfill({ json: { data: { fingerprint: "fixture", records: server.plain } } });
      case "enable":
        for (const row of request.postDataJSON().records) save({ ...row, version: 1 });
        server.plain = [];
        server.encrypted = true;
        return route.fulfill({ status: 204 });
      case "disable":
        server.plain = request.postDataJSON().records;
        server.encrypted = false;
        records.clear();
        server.seq = 0;
        return route.fulfill({ status: 204 });
      case "spaces":
        return route.fulfill({ json: { data: { spaces: [space] } } });
      case "invitations":
        return route.fulfill({ json: { items: [], total: 0 } });
      case `spaces/${account}/records`: {
        const after = Number(new URL(request.url()).searchParams.get("after"));
        const items = [...records.values()].filter((record) => record.seq > after);
        items.sort((one, two) => one.seq - two.seq);
        return route.fulfill({ json: { items, total: items.length } });
      }
      case "changes":
      case "restore":
        for (const change of request.postDataJSON().changes) save(change);
        return route.fulfill({ status: 204 });
    }
    return route.abort();
  });
  return () => {
    records.clear();
    server.restoreSeq = 0;
    server.seq++;
  };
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

  await page.route("**/web/api/auth/sessions", (route) => {
    expect(route.request().headers()["x-milestones-owner"]).toBe(account);
    return route.fulfill({ json: { items: [], total: 0 } });
  });
  await page.getByRole("button", { name: "Active Sessions" }).click();
  const sessions = page.getByRole("dialog", { name: "Active Sessions" });
  await expect(sessions.getByText("No active sessions.")).toBeVisible();
  await sessions.getByRole("button", { name: "Close Active Sessions" }).click();
  await expect(page.getByRole("heading", { name: "Unlock Your Data" })).toBeVisible();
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
    expect(await cacheCounts(page, true)).toEqual([1, 1]);
    await page.getByRole("button", { name: "I Turned It Off" }).click();
    await expect(menu(page)).toBeVisible();
    expect(await cacheCounts(page)).toEqual([0, 0]);
    await page.reload();
    await expect(menu(page)).toBeVisible();
  });

async function createProject(page: Page, title: string) {
  await page.getByRole("button", { name: "New", exact: true }).click();
  await page.getByText("New Project", { exact: true }).click();
  await page.getByLabel("Project Name").fill(title);
  await page.getByRole("button", { name: "Create Project", exact: true }).click();
  await expect(page.getByRole("heading", { name: title })).toBeVisible();
}

test("Replace Key says that the sharing code changes before creating a new key", async ({
  page,
}) => {
  test.slow();
  const server = await encryption(page);
  await sealedRecords(page, server);
  const enabled = page.waitForResponse(
    (response) => response.url().endsWith("/sealed/enable") && response.status() === 204,
    { timeout: 45_000 }
  );
  const { dialog } = await turnOn(page);
  await enabled;
  await expect(dialog).toHaveCount(0, { timeout: 15_000 });
  await menu(page).click();
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("button", { name: "Encryption", exact: true }).click();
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
  test.slow();
  const server = await encryption(page);
  await sealedRecords(page, server);
  const { dialog } = await turnOn(page);
  await expect(dialog).toHaveCount(0, { timeout: 15_000 });
  await openSettings(page);
  await dialog.getByRole("button", { name: "Files From Deleted Goals" }).click();
  await expect(dialog).toContainText("No files from deleted goals are available.");
  await expect(dialog.getByRole("button", { name: "Download a Copy" })).toHaveCount(0);
  await dialog.getByRole("button", { name: "Back", exact: true }).click();
  await expect(dialog.getByRole("button", { name: "Files From Deleted Goals" })).toBeVisible();
});

test("an unavailable invitation inbox does not block encrypted planning", async ({ page }) => {
  test.slow();
  const server = await encryption(page);
  await sealedRecords(page, server);
  await page.route("**/web/api/v1/sealed/invitations", (route) => route.fulfill({ status: 503 }));
  await turnOn(page);
  await createProject(page, "Rhubarb shed");
  expect(server.encrypted).toBe(true);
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
  await expect(section).toBeVisible();
  if (await device.getByRole("button", { name: "Expand No Goal" }).isVisible()) {
    await section.click();
  }
  for (const name of projects) await expect(device.getByRole("link", { name })).toBeVisible();
}

test("two browsers reload every project after encryption is turned off and on", async ({
  page,
  browser,
}) => {
  test.setTimeout(120_000);
  const server = await encryption(page);
  await sealedRecords(page, server);
  const other = await browser.newPage({ serviceWorkers: "block" });
  await unshared(other);
  await encryption(other, server);
  await sealedRecords(other, server);
  for (const device of [page, other]) {
    await device.route(/\/web\/api\/v1\/(?!sealed)/, (route) =>
      server.encrypted
        ? route.fulfill({
            status: 409,
            json: { error: "The account is encrypted.", code: "ACCOUNT_ENCRYPTED" },
          })
        : route.fallback()
    );
  }
  try {
    const first = await turnOn(page);
    await createProject(page, "Rhubarb shed");
    await page.getByRole("link", { name: "Home", exact: true }).click();
    await createProject(page, "Apple orchard");
    await unlock(other, first.recovery, ["Rhubarb shed", "Apple orchard"]);
    expect((await cacheCounts(other))[1]).toBeGreaterThan(1);

    const dialog = await openSettings(page);
    await dialog.getByRole("button", { name: "Turn Off", exact: true }).click();
    await dialog.getByRole("button", { name: "Turn Off Encryption" }).click();
    await expect(dialog).toHaveCount(0);
    await other.reload();
    await other.getByRole("button", { name: "I Turned It Off" }).click();
    await expect(menu(other)).toBeVisible();
    expect(await cacheCounts(other)).toEqual([0, 0]);

    const second = await turnOn(page);
    await createProject(page, "Pond");
    for (const device of [page, other]) {
      await unlock(device, second.recovery, ["Rhubarb shed", "Apple orchard", "Pond"]);
    }
  } finally {
    await other.close();
  }
});

test("an encrypted project keeps its name out of the tab title", async ({ page }) => {
  const server = await encryption(page);
  await sealedRecords(page, server);
  await turnOn(page);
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
  const restore = await sealedRecords(page, server);
  const notify = await cursors(page);
  await turnOn(page);
  await createProject(page, "Rhubarb shed");
  await page.getByRole("link", { name: "Home", exact: true }).click();
  await notify("1");
  // IndexedDB also stores one metadata row, which can exist before any records do.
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
        const request = indexedDB.open("milestones-encryption", 1);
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
  await sealedRecords(page, server);
  const other = await context.newPage();
  await encryption(other, server);
  await sealedRecords(other, server);
  const refresh = await cursors(page);
  const refreshOther = await cursors(other);
  const { recovery } = await turnOn(page);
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
  await unlock(other, recovery, [...projects, "Earlier pond"]);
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
  await unlock(other, recovery, projects);
  await expect(review(other)).toBeVisible();
  const download = page.waitForEvent("download");
  await page.getByRole("button", { name: "Download Earlier ZIP" }).click();
  const zip = await download;
  expect((await readFile(await zip.path())).includes("Earlier pond")).toBe(true);
  await page.getByRole("button", { name: "Keep Both for Now" }).click();
  expect(await cachedRecords(other)).toEqual(previous);
});

test("the encrypted backup preview checks the file size before reading it", async ({ page }) => {
  const server = await encryption(page);
  await sealedRecords(page, server);
  const connecting = page.waitForEvent("worker");
  await turnOn(page);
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
  await expect(page.getByRole("alert")).toHaveText(
    "A device can handle backups of up to 512 MiB. Select fewer projects or leave out the attachments."
  );
});

test("an encrypted account writes and restores its backups on the device", async ({ page }) => {
  // The flow derives several password keys, including on slow browser workers.
  test.setTimeout(120_000);
  const server = await encryption(page);
  await sealedRecords(page, server);
  await page.addInitScript(() =>
    Object.defineProperty(window, "showSaveFilePicker", { value: undefined })
  );
  await turnOn(page);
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
  await button("Next").click();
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
  await expect(page.getByRole("alert")).toHaveText(
    "The password is incorrect or the encrypted backup is damaged.",
    { timeout: 20_000 }
  );
  await page.getByLabel("Backup Password").fill("example key");
  await button("Preview Backup").click();
  await button("Merge Backup").click();
  await expect(page.getByRole("alert")).toHaveText(
    "The backup overlaps existing records. No records were imported.",
    { timeout: 20_000 }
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
  const restoring = page.waitForRequest("**/web/api/v1/sealed/restore", { timeout: 30_000 });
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
