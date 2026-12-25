import { goalSchema, projectSchema } from "@milestones/contracts";
import { z } from "zod";

const maxRows = 100;
const maxBytes = 256 * 1024;
const lifetime = 5 * 60 * 1000;
const storeName = "home";
const marker = z.strictObject({ epoch: z.uuid(), owner: z.uuid().nullable() });
const goal = goalSchema.pick({ id: true, title: true, color: true }).strict();
const project = z.strictObject({
  id: projectSchema.shape.id,
  title: projectSchema.shape.title,
  goalId: projectSchema.shape.goalId,
  status: projectSchema.shape.status,
  archived: projectSchema.shape.archived,
});
const directory = z
  .strictObject({
    goals: z.array(goal).max(maxRows),
    projects: z.array(project).max(maxRows),
  })
  .refine(({ goals, projects }) => {
    const count = goals.length + projects.length;
    const ids = new Set(goals.map((item) => item.id));
    return (
      count <= maxRows &&
      projects.every((item) => item.goalId === null || ids.has(item.goalId)) &&
      new Set([...goals, ...projects].map((item) => item.id)).size === count
    );
  });
const snapshot = z.strictObject({
  schema: z.literal(1),
  scope: z.string(),
  owner: z.uuid(),
  epoch: z.uuid(),
  savedAt: z.int().nonnegative(),
  directory,
});

type Marker = z.infer<typeof marker>;
export type HomeLease = Readonly<{ owner: string; epoch: string }>;
export type HomeDirectory = z.infer<typeof directory>;

function scope() {
  return new URL("/web/api", window.location.origin).href;
}

// Serialize changes to the lease and the sole snapshot in the same transaction.
// An unavailable, blocked or evicted database must never prevent sign-in.
function access<T>(
  operation: (store: IDBObjectStore, current: Marker) => T,
  timeout = 750
): Promise<T | undefined> {
  return new Promise<T | undefined>((resolve) => {
    let expired = false;
    let transaction: IDBTransaction | undefined;
    const open = indexedDB.open("milestones-home", 1);
    const timer = window.setTimeout(() => {
      expired = true;
      resolve(undefined);
      try {
        transaction?.abort();
      } catch {
        // The transaction may already be committing.
      }
    }, timeout);
    function finish(result?: T) {
      window.clearTimeout(timer);
      resolve(result);
    }
    open.onupgradeneeded = () => open.result.createObjectStore(storeName);
    open.onerror = () => finish();
    open.onsuccess = () => {
      const db = open.result;
      try {
        if (expired) return;
        const tx = db.transaction(storeName, "readwrite");
        transaction = tx;
        let result: T;
        tx.oncomplete = () => finish(result);
        tx.onabort = () => finish();
        const store = tx.objectStore(storeName);
        const request = store.get("marker");
        request.onsuccess = () => {
          try {
            const parsed = marker.safeParse(request.result);
            const current = parsed.success ? parsed.data : reset(store, null);
            result = operation(store, current);
          } catch {
            tx.abort();
          }
        };
      } catch {
        finish();
      } finally {
        db.close();
      }
    };
  }).catch(() => undefined);
}

function reset(store: IDBObjectStore, owner: string | null) {
  const next = { epoch: crypto.randomUUID(), owner };
  store.clear();
  store.put(next, "marker");
  return next;
}

// Observe before requesting /me. Never use a stored owner to identify the caller.
export function observeHomeEpoch() {
  // Allow a cold database open, then skip the cache so sign-in can continue.
  return access((_, current) => current.epoch, 150);
}

// Only claim with the approved account from that verification. Reject a delayed
// verification if another tab has already signed out or switched accounts.
export function claimHome(
  epoch: string | undefined,
  owner: string
): Promise<HomeLease | undefined> {
  if (!epoch || !z.uuid().safeParse(owner).success) return Promise.resolve(undefined);
  return access((store, current) => {
    if (current.epoch !== epoch) return;
    if (current.owner !== owner) return { owner, epoch: reset(store, owner).epoch };
    return { owner, epoch: current.epoch };
  });
}

export function purgeHome(owner?: string) {
  return access((store, current) => {
    if (owner && current.owner !== owner) return;
    reset(store, null);
    return true;
  });
}

function matches(current: Marker, lease: HomeLease) {
  return current.epoch === lease.epoch && current.owner === lease.owner;
}

function bounded(value: unknown): value is string {
  return (
    typeof value === "string" &&
    value.length <= maxBytes &&
    new TextEncoder().encode(value).byteLength <= maxBytes
  );
}

export async function readHome(lease: HomeLease): Promise<HomeDirectory | undefined> {
  const request = await access((store, current) =>
    matches(current, lease) ? store.get("snapshot") : undefined
  );
  const raw: unknown = request?.result;
  if (!bounded(raw)) return;
  try {
    const entry = snapshot.parse(JSON.parse(raw));
    const age = Date.now() - entry.savedAt;
    if (matches(entry, lease) && entry.scope === scope() && age >= 0 && age < lifetime)
      return entry.directory;
  } catch {
    return;
  }
}

// Only publish a complete, unfiltered directory whose every page identified
// the leased owner. Project explicitly so extra DTO fields never reach disk.
export function saveHome(lease: HomeLease, data: HomeDirectory | undefined) {
  return access((store, current) => {
    if (!matches(current, lease)) return;
    store.delete("snapshot");
    if (!data || data.goals.length + data.projects.length > maxRows) return;
    const parsed = directory.safeParse({
      goals: data.goals.map(({ id, title, color }) => ({ id, title, color })),
      projects: data.projects.map(({ id, title, goalId, status, archived }) => ({
        id,
        title,
        goalId,
        status,
        archived,
      })),
    });
    if (!parsed.success) return;
    const raw = JSON.stringify({
      schema: 1,
      scope: scope(),
      ...current,
      savedAt: Date.now(),
      directory: parsed.data,
    });
    if (!bounded(raw)) return;
    store.put(raw, "snapshot");
    return true;
  });
}
