/** Sealed records and the nonsecret vault history this browser checked. */

import { forgetKept } from "@rsauth/vault/kept";

const records = "records";
const memory = "memory";
const verifiedSession = "verified-session";

type Row = { seq: number; record: string };
type Checkpoint = { boundary: string; list: string };
type Marker = {
  lease: string;
  complete?: { identity: string; count: number; seq: number; history?: string };
};

function boundaries(seen: string | undefined): Record<string, { history: string; seq: number }> {
  return seen ? (JSON.parse(seen).recordSnapshots ?? {}) : {};
}

function cachedHistory(row: Row): string | undefined {
  try {
    return JSON.parse(row.record).cachedHistory;
  } catch {
    // A damaged row must not prevent replacing the cache with a verified copy.
    return undefined;
  }
}

function reviewedCopies(copies: string) {
  let entries: unknown;
  try {
    entries = JSON.parse(copies);
  } catch {
    return;
  }
  if (!Array.isArray(entries) || !entries.length) return;
  const reviewed = new Map<string, unknown[]>();
  for (const entry of entries) {
    if (!Array.isArray(entry) || entry.length !== 2) return;
    const [space, rows] = entry;
    if (typeof space !== "string" || !space || reviewed.has(space)) return;
    if (!Array.isArray(rows) || !rows.length) return;
    reviewed.set(space, rows);
  }
  return reviewed;
}

function matchReviewed(
  store: IDBObjectStore,
  key: [account: string, identity: string, space: string],
  lease: string,
  rows: unknown[],
  matched: () => void
) {
  const marker: IDBRequest<Marker | undefined> = store.get(key);
  marker.onsuccess = () => {
    const complete = marker.result?.complete;
    if (marker.result?.lease !== lease || complete?.identity !== key[1]) return;
    if (complete.count !== rows.length) return;
    const active = IDBKeyRange.bound(key, [...key, []], true, true);
    const request: IDBRequest<Row[]> = store.getAll(active);
    request.onsuccess = () => {
      const current = request.result.sort((a, b) => a.seq - b.seq);
      if (current.length !== rows.length || current.at(-1)?.seq !== complete.seq) return;
      if (current.every((row, index) => row.record === JSON.stringify(rows[index]))) matched();
    };
  };
}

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

async function write(store: string, change: (store: IDBObjectStore) => void, also?: string) {
  const transaction = (await database()).transaction(also ? [store, also] : store, "readwrite", {
    durability: "strict",
  });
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
  const run = () => write(records, change, memory);
  // The readwrite transaction also serializes the marker check and update without Web Locks.
  return navigator.locks ? navigator.locks.request(`milestones.records.${account}`, run) : run();
}

/** One cache per unlocked device. Only the last reader may extend or remove its copy. */
export function recordCache(account: string, place: string, before: string | undefined) {
  const leases = new Map<string, { lease: string; replace: boolean }>();
  let identity: string;

  // A shared checkpoint belongs to the same sign-in observation as its cached rows.
  function spaceKey(space: string) {
    return space === account ? space : `${space}/${place}`;
  }

  function access(
    space: string,
    change: (store: IDBObjectStore, rows: IDBKeyRange, marker?: Marker) => void,
    reading = false
  ) {
    const key = [account, identity, spaceKey(space)];
    const rows = IDBKeyRange.bound(key, [...key, []], true, true);
    const expected = before;
    return locked(account, (store) => {
      const current: IDBRequest<Marker | undefined> = store.get(key);
      if (reading) {
        current.onsuccess = () => change(store, rows, current.result);
        return;
      }
      // A new lease alone cannot authorize displacing a newer tab's reviewed checkpoint.
      const seen = store.transaction.objectStore(memory).get(place);
      seen.onsuccess = () => {
        if (seen.result === expected) change(store, rows, current.result);
      };
    });
  }

  // A tab can lose its lease between saving a page and publishing its boundary.
  // Only advance the observation when every changed space still matches.
  function whenCurrent(
    cache: IDBObjectStore,
    expected: string | undefined,
    after: string,
    save: () => void
  ) {
    const prior = boundaries(expected);
    const changed = Object.entries(boundaries(after)).filter(
      ([space, next]) => prior[space]?.history !== next.history || prior[space]?.seq !== next.seq
    );
    let pending = changed.length;
    if (!pending) return save();
    for (const [space, next] of changed) {
      const session = leases.get(space);
      if (!session || session.replace) return;
      const marker: IDBRequest<Marker | undefined> = cache.get([
        account,
        identity,
        spaceKey(space),
      ]);
      marker.onsuccess = () => {
        const complete = marker.result?.complete;
        if (
          marker.result?.lease !== session.lease ||
          complete?.identity !== identity ||
          complete.history !== next.history ||
          complete.seq !== next.seq
        )
          return;
        pending -= 1;
        if (!pending) save();
      };
    }
  }

  return {
    remembered: () => readMemory(place),
    async remember(after: string) {
      const expected = before;
      let saved = false;
      await write(
        memory,
        (store) => {
          const row: IDBRequest<string | undefined> = store.get(place);
          row.onsuccess = () => {
            if (row.result === after) {
              saved = true;
            } else if (row.result === expected) {
              whenCurrent(store.transaction.objectStore(records), expected, after, () => {
                store.put(after, place);
                saved = true;
              });
            }
          };
        },
        records
      );
      if (saved) before = after;
      return saved;
    },
    bindCache(fingerprint: string) {
      if (identity !== fingerprint) leases.clear();
      identity = fingerprint;
    },
    async kept(space: string) {
      leases.delete(space);
      if (!identity) return "[]";
      const session = { lease: crypto.randomUUID(), replace: true };
      let list = "[]";
      await access(
        space,
        (store, rows, marker) => {
          // Keep the previous copy until a fresh download can replace it.
          const claim = () =>
            store.put({ ...marker, lease: session.lease }, [account, identity, spaceKey(space)]);
          const complete = marker?.complete;
          if (complete?.identity !== identity || !Number.isSafeInteger(complete.seq)) {
            claim();
            return;
          }
          const all: IDBRequest<Row[]> = store.getAll(rows);
          all.onsuccess = () => {
            const copy = all.result.sort((a, b) => a.seq - b.seq);
            const last = copy.at(-1);
            if (last && complete.count === copy.length && complete.seq === last.seq) {
              complete.history = cachedHistory(last);
              session.replace = false;
              list = `[${copy.map((row) => row.record).join(",")}]`;
            }
            claim();
          };
        },
        true
      );
      leases.set(space, session);
      return list;
    },
    async keptCheckpoint(space: string, history: string, seq: string) {
      const key = [account, identity, spaceKey(space), []];
      const saved: Checkpoint | undefined = await result((await read(records)).get(key));
      return saved?.boundary === `${history}/${seq}` ? saved.list : "[]";
    },
    async keep(space: string, after: string, list: string, checkpoint?: string): Promise<boolean> {
      const session = leases.get(space);
      if (!session) return false;
      const cacheIdentity = identity;
      let saved = false;
      try {
        const page: { kind: string; id: string; seq: number; cachedHistory?: string }[] =
          JSON.parse(list);
        const last = page.at(-1);
        if (!last || !page.every(({ seq }) => Number.isSafeInteger(seq))) return false;
        const startsCopy = after === "0";
        const append = (store: IDBObjectStore, rows: IDBKeyRange) => {
          if (startsCopy) store.delete(rows);
          for (const row of page) {
            const key = [account, cacheIdentity, spaceKey(space), row.kind, row.id];
            store.put({ seq: row.seq, record: JSON.stringify(row) } satisfies Row, key);
          }
          // A complete prefix through seq, including tombstones. Updates may skip positions.
          const count = store.count(rows);
          count.onsuccess = () => {
            const complete = {
              identity: cacheIdentity,
              count: count.result,
              seq: last.seq,
              history: last.cachedHistory,
            };
            const next: Marker = { lease: session.lease, complete };
            const put = store.put(next, [account, cacheIdentity, spaceKey(space)]);
            put.onsuccess = () => {
              saved = true;
            };
          };
        };
        await access(space, (store, rows, marker) => {
          if (marker?.lease !== session.lease) return;
          if (!startsCopy && (session.replace || String(marker.complete?.seq) !== after)) return;
          const save = () => {
            if (startsCopy) return append(store, rows);
            const count = store.count(rows);
            count.onsuccess = () => {
              if (marker.complete?.count === count.result) append(store, rows);
            };
          };
          const [history, position] = checkpoint?.split("/") ?? [];
          if (
            !checkpoint ||
            !history ||
            !marker.complete ||
            String(marker.complete.seq) !== position
          )
            return save();
          // The checkpoint key falls just outside the range of active records.
          const key = [account, cacheIdentity, spaceKey(space), []];
          const previous: IDBRequest<Checkpoint | undefined> = store.get(key);
          previous.onsuccess = () => {
            if (previous.result?.boundary === checkpoint) return save();
            const current: IDBRequest<Row[]> = store.getAll(rows);
            current.onsuccess = () => {
              const copy = current.result.sort((a, b) => a.seq - b.seq);
              const last = copy.at(-1);
              if (copy.length === marker.complete?.count && last?.seq === marker.complete.seq) {
                if (cachedHistory(last) === history) {
                  const list = `[${copy.map((row) => row.record).join(",")}]`;
                  store.put({ boundary: checkpoint, list } satisfies Checkpoint, key);
                }
              }
              save();
            };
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
    async forgetReviewed(copies: string) {
      const reviewed = reviewedCopies(copies);
      if (!reviewed) return false;
      const expected = before;
      const cacheIdentity = identity;
      const selected = new Map<string, string>();
      for (const space of reviewed.keys()) {
        const session = leases.get(space);
        if (!session || session.replace) return false;
        selected.set(space, session.lease);
      }

      let removed = false;
      await locked(account, (store) => {
        const remaining = reviewed.entries();
        // Read one space at a time. Only the final match queues the deletes in this transaction.
        function checkNext() {
          const entry = remaining.next();
          if (entry.done) {
            for (const space of selected.keys())
              store.delete(under(account, cacheIdentity, spaceKey(space)));
            removed = true;
            return;
          }
          const [space, rows] = entry.value;
          const lease = selected.get(space);
          if (lease)
            matchReviewed(store, [account, cacheIdentity, spaceKey(space)], lease, rows, checkNext);
        }
        const seen = store.transaction.objectStore(memory).get(place);
        seen.onsuccess = () => {
          if (seen.result === expected) checkNext();
        };
      });
      if (removed) {
        for (const [space, lease] of selected) {
          if (leases.get(space)?.lease === lease) leases.delete(space);
        }
      }
      return removed;
    },
    async dropKept(space: string) {
      const session = leases.get(space);
      leases.delete(space);
      if (!session) return;
      await access(space, (store, _, marker) => {
        if (marker?.lease === session.lease)
          store.delete(under(account, identity, spaceKey(space)));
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

export function forgetMemory(place: string) {
  return write(memory, (store) => store.delete(place));
}

/** Persist the owner of the verified browser cookie for cleanup after a reload. */
export function rememberVerifiedSession(account: string) {
  return write(memory, (store) => store.put(account, verifiedSession));
}

export function verifiedSessionOwner() {
  return readMemory(verifiedSession);
}

export async function endSession(owner: string | undefined) {
  if (owner) {
    await forgetKept(vaultServer, owner);
    await write(memory, (store) => {
      const current: IDBRequest<string | undefined> = store.get(verifiedSession);
      current.onsuccess = () => {
        if (current.result === owner) store.delete(verifiedSession);
      };
    });
  }
  return (await result((await read(records)).count())) > 0;
}

export function clearEncryptedCache() {
  return write(records, (store) => store.clear());
}
