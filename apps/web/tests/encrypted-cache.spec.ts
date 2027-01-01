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
async function open(page: Page, identity: string, place = "place") {
  const script = await readFile(new URL("../src/encryption/storage.ts", import.meta.url), "utf8");
  await page.route("**/cache-test/", (route) =>
    route.fulfill({
      contentType: "text/html",
      body: `<!doctype html><script type="importmap">
        {"imports":{"@rsauth/vault/kept":"./kept.js"}}
      </script>`,
    })
  );
  // The unbundled module needs the session dependency resolved. These tests use
  // the real record cache and cannot call session cleanup through this fixture.
  await page.route("**/cache-test/kept.js", (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: "export function forgetKept() { throw new Error('Session cleanup requires the web app.'); }",
    })
  );
  await page.route("**/cache-test/storage.js", (route) =>
    route.fulfill({ contentType: "text/javascript", body: stripTypeScriptTypes(script) })
  );
  await page.goto("/cache-test/");
  await page.evaluate(
    async ({ identity, place }) => {
      const path = "./storage.js";
      const { recordCache, readMemory } = await import(path);
      window.cache = recordCache("account", place, await readMemory(place));
      window.cache.bindCache(identity);
    },
    { identity, place }
  );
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
      return window.cache.keep("space", String(after), JSON.stringify(rows));
    },
    { ids, after }
  );
}

test("starting over resets positions but key replacement preserves the copy", async ({ page }) => {
  await open(page, "original sharing identity");
  expect(await keep(page, ["one"])).toBe(false);
  expect(await read(page)).toEqual([]);
  expect(await keep(page, [])).toBe(false);
  expect(await keep(page, ["one", "two", "three"])).toBe(true);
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
  expect(await keep(page, ["three"], 2)).toBe(false);
  await other.evaluate(() => window.cache.dropKept("space"));
  expect(await keep(page, ["three"], 2)).toBe(false);
  expect(await read(other)).toEqual([]);
  await keep(other, ["one", "two", "three"]);
  await page.evaluate(() => window.cache.dropKept("space"));
  expect(await read(page)).toEqual(["one", "two", "three"]);
});

test("a failed page cannot advance the saved position past a gap", async ({ page }) => {
  await open(page, "identity");
  await read(page);
  await keep(page, ["one", "two"]);
  expect(await page.evaluate(() => window.cache.keep("space", "2", "invalid"))).toBe(false);
  expect(await keep(page, ["four"], 3)).toBe(false);
  expect(await read(page)).toEqual(["one", "two"]);
  await keep(page, ["three", "four"], 2);
  expect(await read(page)).toEqual(["one", "two", "three", "four"]);
});

test("a page can extend only the position that was saved", async ({ page }) => {
  await open(page, "identity");
  await read(page);
  expect(await keep(page, ["one", "two"])).toBe(true);
  expect(await keep(page, ["four"], 3)).toBe(false);
  expect(await read(page)).toEqual(["one", "two"]);
  expect(await keep(page, ["three", "four"], 2)).toBe(true);
  expect(await read(page)).toEqual(["one", "two", "three", "four"]);
});

test("a fresh page replaces the saved copy through its current lease", async ({ page }) => {
  await open(page, "identity");
  await read(page);
  expect(await keep(page, ["one", "two"])).toBe(true);
  expect(await read(page)).toEqual(["one", "two"]);
  expect(await keep(page, ["replacement"])).toBe(true);
  expect(await read(page)).toEqual(["replacement"]);
});

test("a cache write is refused when the transaction aborts after its requests succeed", async ({
  page,
}) => {
  await open(page, "identity");
  await read(page);
  expect(await keep(page, ["one", "two"])).toBe(true);
  const saved = await page.evaluate(async () => {
    const put = IDBObjectStore.prototype.put;
    IDBObjectStore.prototype.put = function (value: unknown, key?: IDBValidKey) {
      const request = put.call(this, value, key);
      if (value && typeof value === "object" && "complete" in value) {
        request.addEventListener("success", () => this.transaction.abort(), { once: true });
      }
      return request;
    };
    try {
      return await window.cache.keep(
        "space",
        "2",
        JSON.stringify([{ kind: "project", id: "three", seq: 3 }])
      );
    } finally {
      IDBObjectStore.prototype.put = put;
    }
  });
  expect(saved).toBe(false);
  expect(await keep(page, ["four"], 3)).toBe(false);
  expect(await read(page)).toEqual(["one", "two"]);
  expect(await keep(page, ["three", "four"], 2)).toBe(true);
});

test("the complete vault observation is saved with strict durability", async ({ page }) => {
  await open(page, "identity");
  const result = await page.evaluate(async () => {
    const path = "./storage.js";
    const { readMemory, recordCache } = await import(path);
    const after = JSON.stringify({ memory: { epoch: 2 }, sealedGroups: "x".repeat(48 * 1024) });
    let durability: IDBTransactionDurability | undefined;
    const put = IDBObjectStore.prototype.put;
    IDBObjectStore.prototype.put = function (value: unknown, key?: IDBValidKey) {
      if (this.name === "memory") durability = this.transaction.durability;
      return put.call(this, value, key);
    };
    try {
      const saved = await window.cache.remember(after);
      const stale = await recordCache("account", "place", undefined).remember("{}");
      return { durability, saved, stale, intact: (await readMemory("place")) === after };
    } finally {
      IDBObjectStore.prototype.put = put;
    }
  });
  expect(result).toEqual({ durability: "strict", saved: true, stale: false, intact: true });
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
            const key = ["account", "identity", "space/place"];
            if (missing === "middle row") key.push("project", "two");
            tx.objectStore("records").delete(key);
            tx.oncomplete = () => resolve();
            tx.onabort = () => reject(tx.error);
            db.close();
          };
        }),
      missing
    );
    expect(await keep(page, ["four"], 3)).toBe(false);
    expect(await read(page)).toEqual([]);
    await keep(page, ["one", "two", "three", "four"]);
    expect(await read(page)).toEqual(["one", "two", "three", "four"]);
  });
}

test("a newer cache preserves the last reviewed revision across a reload", async ({ page }) => {
  await open(page, "identity");
  const save = (after: number, title: string, checkpoint?: string) =>
    page.evaluate(
      ({ after, title, checkpoint }) =>
        window.cache.keep(
          "space",
          String(after),
          JSON.stringify([
            { kind: "project", id: "one", seq: after + 1, title, cachedHistory: "history" },
          ]),
          checkpoint
        ),
      { after, title, checkpoint }
    );

  await read(page);
  expect(await save(0, "reviewed")).toBe(true);
  expect(await save(1, "newer", "history/1")).toBe(true);
  expect(await save(2, "newest", "history/1")).toBe(true);

  await open(page, "identity");
  const copies = await page.evaluate(async () => ({
    active: JSON.parse(await window.cache.kept("space")),
    prior: JSON.parse(await window.cache.keptCheckpoint("space", "history", "1")),
    otherHistory: JSON.parse(await window.cache.keptCheckpoint("space", "other", "1")),
  }));
  expect(copies.active).toMatchObject([{ title: "newest" }]);
  expect(copies.prior).toMatchObject([{ title: "reviewed" }]);
  expect(copies.otherHistory).toEqual([]);

  await page.evaluate(() => window.cache.dropKept("space"));
  expect(await page.evaluate(() => window.cache.keptCheckpoint("space", "history", "1"))).toBe(
    "[]"
  );
});

test("only a tab with the current observation and lease may publish a checkpoint", async ({
  page,
  context,
}) => {
  const save = (tab: Page, seq: number) =>
    tab.evaluate(
      (seq) =>
        window.cache.keep(
          "space",
          "0",
          JSON.stringify([{ kind: "project", id: "one", seq, cachedHistory: "history" }]),
          seq > 1 ? "history/1" : undefined
        ),
      seq
    );
  const publish = (tab: Page, seq: number, history = "history") =>
    tab.evaluate(
      (seen) => window.cache.remember(seen),
      JSON.stringify({ recordSnapshots: { space: { history, seq } } })
    );

  await open(page, "identity");
  await read(page);
  expect(await save(page, 1)).toBe(true);
  const other = await context.newPage();
  await open(other, "identity");
  expect(await publish(page, 1)).toBe(true);

  // The other tab has the newest lease but opened before the observation was saved.
  expect(await read(other)).toEqual(["one"]);
  expect(await save(other, 2)).toBe(false);
  expect(await page.evaluate(() => window.cache.kept("space"))).toContain('"seq":1');

  expect(await save(page, 2)).toBe(true);
  expect(await publish(page, 2, "different")).toBe(false);
  expect(await publish(page, 3)).toBe(false);
  // A reader can take the lease after the write and before the writer publishes.
  await open(other, "identity");
  expect(await read(other)).toEqual(["one"]);
  expect(await publish(page, 2)).toBe(false);
  expect(await save(other, 3)).toBe(true);
  expect(await publish(other, 3)).toBe(true);
  expect(
    await other.evaluate(() => window.cache.keptCheckpoint("space", "history", "1"))
  ).toContain('"seq":1');
});

test("different sign-in names do not displace each other's shared cache", async ({
  page,
  context,
}) => {
  await open(page, "identity");
  await read(page);
  expect(await keep(page, ["reviewed"])).toBe(true);

  const other = await context.newPage();
  await open(other, "identity", "other");
  expect(await read(other)).toEqual([]);
  expect(await keep(other, ["other-copy"])).toBe(true);

  expect(await read(page)).toEqual(["reviewed"]);
  expect(await read(other)).toEqual(["other-copy"]);
});

test("discard checks every reviewed space before deleting any copy or checkpoint", async ({
  page,
}) => {
  await open(page, "identity");
  const result = await page.evaluate(async () => {
    const cache = window.cache;
    const spaces = ["account", "project", "other"];
    const row = (id: string, seq: number) => ({ kind: "task", id, cachedHistory: "history", seq });
    const reviewed = spaces.slice(0, 2).map((id) => [id, [row(id, 2)]]);
    const discard = (copies: unknown) => cache.forgetReviewed(JSON.stringify(copies));
    const inspect = async () =>
      Promise.all(
        spaces.map(async (id) => ({
          copy: JSON.parse(await cache.kept(id)),
          checkpoint: JSON.parse(await cache.keptCheckpoint(id, "history", "1")),
        }))
      );
    for (const id of spaces) {
      await cache.kept(id);
      await cache.keep(id, "0", JSON.stringify([row(id, 1)]));
      await cache.keep(id, "1", JSON.stringify([row(id, 2)]), "history/1");
    }
    const before = await inspect();
    const empty = await discard([]);
    const duplicate = await discard([reviewed[0], reviewed[0]]);
    const stale = await discard([reviewed[0], ["project", [row("changed", 2)]]]);
    const retained = await inspect();
    const removed = await discard(reviewed);
    return { before, empty, duplicate, stale, retained, removed, after: await inspect() };
  });
  expect(result.empty).toBe(false);
  expect(result.duplicate).toBe(false);
  expect(result.stale).toBe(false);
  expect(result.retained).toEqual(result.before);
  for (const saved of result.before) {
    expect(saved).toMatchObject({ copy: [{ seq: 2 }], checkpoint: [{ seq: 1 }] });
  }
  expect(result.removed).toBe(true);
  expect(result.after).toEqual([
    { copy: [], checkpoint: [] },
    { copy: [], checkpoint: [] },
    result.before[2],
  ]);
});

test("discard requires the current reader and observation even when the rows still match", async ({
  page,
  context,
}) => {
  await open(page, "identity");
  const selected = ["account", "project"];
  const rows = [{ id: "one", kind: "task", seq: 1 }];
  const copies = JSON.stringify(selected.map((id) => [id, rows]));
  await page.evaluate(
    async ({ selected, rows }) => {
      for (const id of selected) {
        await window.cache.kept(id);
        await window.cache.keep(id, "0", JSON.stringify(rows));
      }
    },
    { selected, rows }
  );

  const other = await context.newPage();
  await open(other, "identity");
  const readCopy = (tab: Page, id: string) => tab.evaluate((id) => window.cache.kept(id), id);
  expect(await readCopy(other, "project")).toBe(JSON.stringify(rows));
  expect(await page.evaluate((copies) => window.cache.forgetReviewed(copies), copies)).toBe(false);
  expect(await readCopy(page, "project")).toBe(JSON.stringify(rows));
  expect(await other.evaluate(() => window.cache.remember("{}"))).toBe(true);
  expect(await page.evaluate((copies) => window.cache.forgetReviewed(copies), copies)).toBe(false);

  expect(await readCopy(other, "account")).toBe(JSON.stringify(rows));
  const accountOnly = JSON.stringify([["account", rows]]);
  expect(await other.evaluate((copies) => window.cache.forgetReviewed(copies), accountOnly)).toBe(
    true
  );
  expect(await readCopy(other, "account")).toBe("[]");
  expect(await readCopy(other, "project")).toBe(JSON.stringify(rows));
});
