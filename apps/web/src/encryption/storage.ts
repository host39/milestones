/** Sealed records and the nonsecret vault history this browser checked. */

import { forgetKept } from "@rsauth/vault/kept";

const records = "records";
const memory = "memory";
const keptAccounts = "kept";

type Row = { seq: number; record: string };
type Marker = { lease: string; complete?: { identity: string; count: number; seq: number } };

let opening: Promise<IDBDatabase> | undefined;

function result<T>(request: IDBRequest<T>) {
  return new Promise<T>((resolve, reject) => {
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
}

function database() {
  opening ??= new Promise<IDBDatabase>((resolve, reject) => {
    const open = indexedDB.open("milestones-sealed", 1);
    let expired = false;
    const timer = setTimeout(() => {
      expired = true;
      reject(new Error("Encrypted storage is blocked."));
    }, 3000);
    open.onupgradeneeded = () => {
      open.result.createObjectStore(records);
      open.result.createObjectStore(memory);
    };
    open.onsuccess = () => {
      clearTimeout(timer);
      if (expired) return open.result.close();
      resolve(open.result);
    };
    open.onerror = () => {
      clearTimeout(timer);
      reject(open.error);
    };
  }).catch((error: unknown) => {
    opening = undefined;
    throw error;
  });
  return opening;
}

async function write(store: string, change: (store: IDBObjectStore) => void) {
  // A separate memory transaction can advance the saved cursor after a record write.
  const options: IDBTransactionOptions | undefined =
    store === records ? { durability: "strict" } : undefined;
  const transaction = (await database()).transaction(store, "readwrite", options);
  return new Promise<void>((resolve, reject) => {
    transaction.oncomplete = () => resolve();
    transaction.onabort = () => reject(transaction.error);
    change(transaction.objectStore(store));
  });
}

async function read(store: string) {
  return (await database()).transaction(store).objectStore(store);
}

function under(...prefix: string[]) {
  return IDBKeyRange.bound(prefix, [...prefix, []]);
}

function locked(account: string, change: (store: IDBObjectStore) => void) {
  const run = () => write(records, change);
  // The readwrite transaction also serializes the marker check and update without Web Locks.
  return navigator.locks ? navigator.locks.request(`milestones.records.${account}`, run) : run();
}

/** One cache per unlocked device. Only the last reader may extend or remove its copy. */
export function recordCache(account: string) {
  const leases = new Map<string, { lease: string; replace: boolean }>();
  let identity: string;

  function access(
    space: string,
    change: (store: IDBObjectStore, rows: IDBKeyRange, marker?: Marker) => void
  ) {
    const key = [account, identity, space];
    const rows = IDBKeyRange.bound(key, [...key, []], true);
    return locked(account, (store) => {
      const current: IDBRequest<Marker | undefined> = store.get(key);
      current.onsuccess = () => change(store, rows, current.result);
    });
  }

  return {
    bindCache(fingerprint: string) {
      if (identity !== fingerprint) leases.clear();
      identity = fingerprint;
    },
    async kept(space: string) {
      leases.delete(space);
      if (!identity) return "[]";
      const session = { lease: crypto.randomUUID(), replace: true };
      let list = "[]";
      await access(space, (store, rows, marker) => {
        // Keep the previous copy until a fresh download can replace it.
        store.put({ ...marker, lease: session.lease }, [account, identity, space]);
        const complete = marker?.complete;
        if (complete?.identity !== identity) return;
        const all: IDBRequest<Row[]> = store.getAll(rows);
        all.onsuccess = () => {
          const copy = all.result.sort((a, b) => a.seq - b.seq);
          if (complete.count !== copy.length || complete.seq !== copy.at(-1)?.seq) return;
          session.replace = false;
          list = `[${copy.map((row) => row.record).join(",")}]`;
        };
      });
      leases.set(space, session);
      return list;
    },
    async keep(space: string, list: string): Promise<boolean> {
      const session = leases.get(space);
      if (!session) return false;
      const cacheIdentity = identity;
      let saved = false;
      try {
        const page: { kind: string; id: string; seq: number }[] = JSON.parse(list);
        const last = page.at(-1);
        if (!last) return false;
        const append = (store: IDBObjectStore, rows: IDBKeyRange) => {
          if (session.replace) store.delete(rows);
          for (const row of page) {
            const key = [account, cacheIdentity, space, row.kind, row.id];
            store.put({ seq: row.seq, record: JSON.stringify(row) } satisfies Row, key);
          }
          // A complete prefix through seq, including tombstones. Updates may skip positions.
          const count = store.count(rows);
          count.onsuccess = () => {
            const complete = { identity: cacheIdentity, count: count.result, seq: last.seq };
            const next: Marker = { lease: session.lease, complete };
            const put = store.put(next, [account, cacheIdentity, space]);
            put.onsuccess = () => {
              saved = true;
            };
          };
        };
        await access(space, (store, rows, marker) => {
          if (marker?.lease !== session.lease) return;
          if (session.replace) return append(store, rows);
          const count = store.count(rows);
          count.onsuccess = () => {
            if (marker.complete?.count === count.result) append(store, rows);
          };
        });
        if (saved && identity === cacheIdentity && leases.get(space) === session) {
          session.replace = false;
          return true;
        }
      } catch {
        // The transaction may abort even after its last request succeeded.
      }
      // Never append beyond a failed page. The last committed prefix still works.
      if (leases.get(space) === session) leases.delete(space);
      return false;
    },
    async forgetReviewed(space: string, expected: string) {
      const session = leases.get(space);
      if (account !== space || !session || session.replace) return false;
      let removed = false;
      await access(space, (store, rows, marker) => {
        if (marker?.lease !== session.lease || marker.complete?.identity !== identity) return;
        const request: IDBRequest<Row[]> = store.getAll(rows);
        request.onsuccess = () => {
          const current = request.result.sort((a, b) => a.seq - b.seq);
          if (!current.length || `[${current.map((row) => row.record).join(",")}]` !== expected)
            return;
          store.delete(under(account, identity, space));
          removed = true;
        };
      });
      if (removed) leases.delete(space);
      return removed;
    },
    async dropKept(space: string) {
      const session = leases.get(space);
      leases.delete(space);
      if (!session) return;
      await access(space, (store, _, marker) => {
        if (marker?.lease === session.lease) store.delete(under(account, identity, space));
      });
    },
  };
}

export function dropKept(account: string) {
  return locked(account, (store) => {
    store.delete(under(account));
  });
}

export const vaultServer = location.origin;

export async function readMemory(place: string): Promise<string | undefined> {
  return result((await read(memory)).get(place));
}

/** Avoid letting an older tab overwrite a different vault observation. */
export async function remember(place: string, before: string | undefined, after: string) {
  let saved = false;
  await write(memory, (store) => {
    const row: IDBRequest<string | undefined> = store.get(place);
    row.onsuccess = () => {
      if (row.result !== before && row.result !== after) return;
      if (row.result !== after) store.put(after, place);
      saved = true;
    };
  });
  return saved;
}

export function forgetMemory(place: string) {
  return write(memory, (store) => store.delete(place));
}

/** Record the verified account before keeping its key, so a denied startup can clean it up. */
export function trackKeptAccount(account: string) {
  return write(memory, (store) => store.put(true, [keptAccounts, account]));
}

async function forgetKey(account: string) {
  await forgetKept(vaultServer, account);
  await write(memory, (store) => store.delete([keptAccounts, account]));
}

/** The browser has one session cookie per origin. Keep only the account it verified. */
export async function forgetOtherSessions(active?: string) {
  const saved = await result((await read(memory)).getAllKeys(under(keptAccounts)));
  await Promise.all(
    saved.map(async (key) => {
      const account = Array.isArray(key) ? key[1] : undefined;
      if (typeof account === "string" && account !== active) await forgetKey(account);
    })
  );
}

/** A denied session may be the first request after a reload, before any account is known. */
export async function endSession(account?: string) {
  if (account) await forgetKey(account);
  else await forgetOtherSessions();
  return (await result((await read(records)).count())) > 0;
}

export function clearEncryptedCache() {
  return write(records, (store) => store.clear());
}
