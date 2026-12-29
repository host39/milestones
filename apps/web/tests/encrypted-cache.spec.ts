import { readFile } from "node:fs/promises";
import { stripTypeScriptTypes } from "node:module";
import { expect, type Page, test } from "@playwright/test";
import type { recordCache } from "../src/encryption/storage";

declare global {
  interface Window {
    cache: ReturnType<typeof recordCache>;
  }
}

// Use the same IndexedDB and Web Locks across real tabs without starting an encryption engine.
async function open(page: Page, identity: string) {
  const script = await readFile(new URL("../src/encryption/storage.ts", import.meta.url), "utf8");
  await page.route("**/cache-test/", (route) =>
    route.fulfill({
      contentType: "text/html",
      body: `<!doctype html><script type="importmap">
        {"imports":{"@rsauth/vault/kept":"./kept.js"}}
      </script>`,
    })
  );
  // Keep the real IndexedDB cleanup and observe which provider keys it asks to forget.
  await page.route("**/cache-test/kept.js", (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: `export const calls = [];
        export async function forgetKept(server, account) { calls.push([server, account]); }`,
    })
  );
  await page.route("**/cache-test/storage.js", (route) =>
    route.fulfill({ contentType: "text/javascript", body: stripTypeScriptTypes(script) })
  );
  await page.goto("/cache-test/");
  await page.evaluate(async (identity) => {
    const path = "./storage.js";
    const { recordCache } = await import(path);
    window.cache = recordCache("account");
    window.cache.bindCache(identity);
  }, identity);
}

function read(page: Page) {
  return page.evaluate(async () => {
    const rows: { id: string }[] = JSON.parse(await window.cache.kept("space"));
    return rows.map(({ id }) => id);
  });
}

function keep(page: Page, ids: string[], after = 0) {
  return page.evaluate(
    ({ ids, after }) => {
      const rows = ids.map((id, i) => ({ kind: "project", id, seq: after + i + 1 }));
      return window.cache.keep("space", JSON.stringify(rows));
    },
    { ids, after }
  );
}

test("known session cleanup forgets only its account on the same origin", async ({ page }) => {
  await open(page, "identity");
  const { known, unknown } = await page.evaluate(async () => {
    const storage = "./storage.js";
    const provider = "./kept.js";
    const { endSession, trackKeptAccount } = await import(storage);
    const { calls } = await import(provider);
    await trackKeptAccount("first-account");
    await trackKeptAccount("second-account");

    await endSession("first-account");
    const known = calls.slice();
    await endSession();
    return { known, unknown: calls.slice(known.length) };
  });
  const origin = new URL(page.url()).origin;
  expect(known).toEqual([[origin, "first-account"]]);
  expect(unknown).toEqual([[origin, "second-account"]]);
});

test("starting over resets positions but key replacement preserves the copy", async ({ page }) => {
  await open(page, "original sharing identity");
  expect(await read(page)).toEqual([]);
  await keep(page, ["one", "two", "three"]);
  await open(page, "original sharing identity");
  expect(await read(page)).toEqual(["one", "two", "three"]);
  await open(page, "fresh sharing identity");
  expect(await read(page)).toEqual([]);
  await keep(page, ["four", "five"]);
  expect(await read(page)).toEqual(["four", "five"]);
  await open(page, "original sharing identity");
  expect(await read(page)).toEqual(["one", "two", "three"]);
});

test("a stale tab cannot append to a dropped copy or remove a rebuilt one", async ({
  page,
  context,
}) => {
  await open(page, "identity");
  await read(page);
  await keep(page, ["one", "two"]);
  const other = await context.newPage();
  await open(other, "identity");
  expect(await read(other)).toEqual(["one", "two"]);
  await other.evaluate(() => window.cache.dropKept("space"));
  await keep(page, ["three"], 2);
  expect(await read(other)).toEqual([]);
  await keep(other, ["one", "two", "three"]);
  await page.evaluate(() => window.cache.dropKept("space"));
  expect(await read(page)).toEqual(["one", "two", "three"]);
});

test("a failed page cannot advance the saved position past a gap", async ({ page }) => {
  await open(page, "identity");
  await read(page);
  await keep(page, ["one", "two"]);
  await page.evaluate(() => window.cache.keep("space", "invalid"));
  await keep(page, ["four"], 3);
  expect(await read(page)).toEqual(["one", "two"]);
  await keep(page, ["three", "four"], 2);
  expect(await read(page)).toEqual(["one", "two", "three", "four"]);
});

for (const missing of ["marker", "middle row"]) {
  test(`a missing ${missing} invalidates the cursor even when the last record survived`, async ({
    page,
  }) => {
    await open(page, "identity");
    await read(page);
    await keep(page, ["one", "two", "three"]);
    await page.evaluate(
      (missing) =>
        new Promise<void>((resolve, reject) => {
          const open = indexedDB.open("milestones-sealed");
          open.onerror = () => reject(open.error);
          open.onsuccess = () => {
            const db = open.result;
            const tx = db.transaction("records", "readwrite");
            const key = ["account", "identity", "space"];
            if (missing === "middle row") key.push("project", "two");
            tx.objectStore("records").delete(key);
            tx.oncomplete = () => resolve();
            tx.onabort = () => reject(tx.error);
            db.close();
          };
        }),
      missing
    );
    await keep(page, ["four"], 3);
    expect(await read(page)).toEqual([]);
    await keep(page, ["one", "two", "three", "four"]);
    expect(await read(page)).toEqual(["one", "two", "three", "four"]);
  });
}
