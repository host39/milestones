/** Sealed records and, when requested, the means to unlock them in this browser. */

const records = "records";
const keys = "keys";

type Row = { seq: number; record: string };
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

/** The sealed records of a space in the order of their positions, as a JSON list. */
export async function kept(account: string, space: string) {
  const rows: Row[] = await result((await read(records)).getAll(under(account, space)));
  rows.sort((a, b) => a.seq - b.seq);
  return `[${rows.map((row) => row.record).join(",")}]`;
}

export function keep(account: string, space: string, list: string) {
  const rows: { kind: string; id: string; seq: number }[] = JSON.parse(list);
  return write(records, (store) => {
    for (const row of rows) {
      const key = [account, space, row.kind, row.id];
      const known: IDBRequest<Row | undefined> = store.get(key);
      known.onsuccess = () => {
        // Another tab may have read further.
        if ((known.result?.seq ?? 0) < row.seq)
          store.put({ seq: row.seq, record: JSON.stringify(row) } satisfies Row, key);
      };
    }
  });
}

export function dropKept(account: string, space?: string) {
  return write(records, (store) => {
    store.delete(space ? under(account, space) : under(account));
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
