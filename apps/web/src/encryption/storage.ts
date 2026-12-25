/** Sealed records and, when requested, the means to unlock them in this browser. */

const records = "records";
const keys = "keys";

type Row = { seq: number; record: string };
type Marker = { lease: string; complete?: { identity: string; count: number; seq: number } };
type KeptKeys = { key: CryptoKey; iv: Uint8Array<ArrayBuffer>; sealed: ArrayBuffer };

let opening: Promise<IDBDatabase> | undefined;

function result<T>(request: IDBRequest<T>) {
  return new Promise<T>((resolve, reject) => {
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
}

function database() {
  opening ??= new Promise<IDBDatabase>((resolve, reject) => {
    const open = indexedDB.open("milestones-encryption", 1);
    let expired = false;
    const timer = setTimeout(() => {
      expired = true;
      reject(new Error("Encrypted storage is blocked."));
    }, 3000);
    open.onupgradeneeded = () => {
      open.result.createObjectStore(records);
      open.result.createObjectStore(keys);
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
  const transaction = (await database()).transaction(store, "readwrite");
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
    const key = [account, space];
    const rows = IDBKeyRange.bound(key, [...key, []], true);
    return locked(account, (store) => {
      const current: IDBRequest<Marker | undefined> = store.get(key);
      current.onsuccess = () => change(store, rows, current.result);
    });
  }

  return {
    bindCache(fingerprint: string) {
      identity = fingerprint;
    },
    async kept(space: string) {
      leases.delete(space);
      if (!identity) return "[]";
      const session = { lease: crypto.randomUUID(), replace: true };
      let list = "[]";
      await access(space, (store, rows, marker) => {
        // Keep the previous copy until a fresh download can replace it.
        store.put({ ...marker, lease: session.lease }, [account, space]);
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
    async keep(space: string, list: string) {
      const session = leases.get(space);
      if (!session) return;
      try {
        const page: { kind: string; id: string; seq: number }[] = JSON.parse(list);
        const last = page.at(-1);
        if (!last) return;
        const append = (store: IDBObjectStore, rows: IDBKeyRange) => {
          if (session.replace) store.delete(rows);
          for (const row of page) {
            const key = [account, space, row.kind, row.id];
            store.put({ seq: row.seq, record: JSON.stringify(row) } satisfies Row, key);
          }
          // A complete prefix through seq, including tombstones. Updates may skip positions.
          const count = store.count(rows);
          count.onsuccess = () => {
            const complete = { identity, count: count.result, seq: last.seq };
            const next: Marker = { lease: session.lease, complete };
            store.put(next, [account, space]);
          };
        };
        await access(space, (store, rows, marker) => {
          if (marker?.lease !== session.lease) return;
          if (session.replace) return append(store, rows);
          const count = store.count(rows);
          count.onsuccess = () => {
            if (marker.complete?.count === count.result) append(store, rows);
            else leases.delete(space);
          };
        });
        session.replace = false;
      } catch {
        // Never append beyond a failed page. The last committed prefix still works.
        leases.delete(space);
      }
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
          store.delete(under(account, space));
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
        if (marker?.lease === session.lease) store.delete(under(account, space));
      });
    },
  };
}

export function dropKept(account: string) {
  return locked(account, (store) => {
    store.delete(under(account));
  });
}

/** The wrapping key is non-exportable. Same-origin scripts can still use it to unlock the data. */
export async function keepKeys(account: string, secret: string) {
  const key = await crypto.subtle.generateKey({ name: "AES-GCM", length: 256 }, false, [
    "encrypt",
    "decrypt",
  ]);
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const bytes = new TextEncoder().encode(secret);
  const sealed = await crypto.subtle.encrypt({ name: "AES-GCM", iv }, key, bytes);
  await write(keys, (store) => store.put({ key, iv, sealed } satisfies KeptKeys, account));
}

export async function keptKeys(account: string) {
  const row: KeptKeys | undefined = await result((await read(keys)).get(account));
  if (!row) return;
  const bytes = await crypto.subtle.decrypt({ name: "AES-GCM", iv: row.iv }, row.key, row.sealed);
  return new TextDecoder().decode(bytes);
}

export function dropKeys(account: string) {
  return write(keys, (store) => store.delete(account));
}

/** A denied session may be the first request after a reload, before any account is known. */
export async function endSession(account?: string) {
  if (account) await dropKeys(account);
  else await write(keys, (store) => store.clear());
  return (await result((await read(records)).count())) > 0;
}

export function clearEncryptedCache() {
  return write(records, (store) => store.clear());
}
