import {
  type Account,
  type Answer,
  type BackupChoice,
  checkBackupSize,
  confirmOptions,
  createOptions,
  Device,
  type Host,
  type Input,
  load,
  memoryPlace,
  newRecoveryKey,
  type RetainedGoalAttachment,
  type Secret,
  unlockOptions,
  type Vault,
  type Way,
} from "@milestones/wasm";
import { forgetKept, type KeptKeys, keepUnlocked } from "@rsauth/vault/kept";
import {
  forgetMemory,
  readMemory,
  recordCache,
  remember,
  vaultServer,
} from "@web/encryption/storage";

// The worker that holds the keys has no network access of its own. The page sends its requests,
// and only sealed records are in them.

export type ToWorker =
  | { kind: "call"; id: number; name: keyof Calls; args: unknown[] }
  | { kind: "answer"; id: number; answer: Answer | undefined };
export type FromWorker =
  | { kind: "locked" }
  | { kind: "done"; id: number; value: unknown }
  | { kind: "failed"; id: number; code: string; message: string }
  | { kind: "send"; id: number; method: string; path: string; body: Input };
export type Calls = typeof calls;

const waiting = new Map<number, (answer: Answer | undefined) => void>();
let requests = 0;
let kept: KeptKeys | undefined;
let owner: string | undefined;
let unlocked: Device | undefined;

function post(message: FromWorker) {
  globalThis.postMessage(message);
}

function host(account: string, place: string, before: string | undefined): Host {
  return {
    async remember(seen) {
      const saved = await remember(place, before, seen);
      if (saved) before = seen;
      return saved;
    },
    ...recordCache(account),
    send(method, path, body) {
      const id = ++requests;
      return new Promise((resolve) => {
        waiting.set(id, resolve);
        post({ kind: "send", id, method, path, body });
      });
    },
  };
}

function device() {
  if (!unlocked) throw new Error("The account is locked.");
  return unlocked;
}

async function read(file: File) {
  return new Uint8Array(await file.arrayBuffer());
}

async function readBackup(file: File) {
  await checkBackupSize(BigInt(file.size));
  return read(file);
}

function watchKept(account: string) {
  return keepUnlocked(vaultServer, account, () => {
    unlocked = undefined;
    post({ kind: "locked" });
  }).catch(() => undefined);
}

const calls = {
  async load(module: ArrayBuffer) {
    await load(module);
  },
  newRecoveryKey,
  unlockOptions,
  createOptions,
  confirmOptions,

  async open(
    account: Account,
    name: string,
    vault?: Vault,
    secret?: Secret,
    reviewRestore = false
  ) {
    if (owner !== account.id || !kept) {
      kept?.close();
      owner = account.id;
      kept = await watchKept(account.id);
    }
    const session = kept;
    const place = memoryPlace(vaultServer, name);
    const seen = await readMemory(place);
    const saved = secret ? undefined : await session?.load();
    const given = saved ? { kind: "kept" as const, keys: saved } : secret;
    try {
      const next = await Device.open(
        host(account.id, place, seen),
        account,
        vault,
        given,
        seen,
        reviewRestore
      );
      if (reviewRestore) {
        session?.close();
        kept = undefined;
        // A reviewed restore can resume a key this browser previously retired.
        // Leave the account's independent sealed cache and history untouched.
        const cleared = await forgetKept(vaultServer, account.id).then(
          () => true,
          () => false
        );
        if (cleared) kept = await watchKept(account.id);
      }
      await kept?.save(await next.keys());
      unlocked = next;
    } catch (error) {
      if (
        error instanceof Error &&
        (error.name === "ENCRYPTION_STARTED_OVER" || (saved && error.name === "ENCRYPTION_LOCKED"))
      )
        await session?.drop();
      throw error;
    }
  },
  async startOver(account: Account, name: string, kid: string) {
    const place = memoryPlace(vaultServer, name);
    const seen = await readMemory(place);
    await Device.startOver(host(account.id, place, seen), kid);
    unlocked = undefined;
    await Promise.all([forgetMemory(place), kept?.drop()]);
  },
  forgetMemory: (name: string) => forgetMemory(memoryPlace(vaultServer, name)),

  async sync() {
    await device().sync();
  },
  request: (method: string, path: string, headers: [string, string][], body: Input) =>
    device().request(method, path, headers, body),
  chat: (path: string, body: string) => device().chat(path, body),
  async upload(path: string, file: File) {
    const type = file.type || "application/octet-stream";
    return device().upload(path, file.name, type, await read(file));
  },
  download: (path: string) => device().download(path),
  retainedGoalAttachments: () => device().retainedGoalAttachments(),
  downloadRetainedGoalAttachment: (id: string) => device().downloadRetainedGoalAttachment(id),
  removeRetainedGoalAttachment: (file: RetainedGoalAttachment) =>
    device().removeRetainedGoalAttachment(file),
  backUp: (choice: BackupChoice, password?: string) => device().backUp(choice, password),
  async previewBackup(file: File, password?: string) {
    return device().previewBackup(await readBackup(file), password);
  },
  async restoreBackup(file: File, password?: string, replacement?: string, transfer?: string) {
    return device().restoreBackup(await readBackup(file), password, replacement, transfer);
  },
  problems: () => device().problems(),
  previousBackup: () => device().previousBackup(),
  acceptServerCopy: (receipt: string) => device().acceptServerCopy(receipt),
  keyOf: (account: string) => device().keyOf(account),
  acceptKey: (account: string, code: string, verified: boolean) =>
    device().acceptKey(account, code, verified),
  admit: (target: string, account: string, code: string, verified: boolean) =>
    device().admit(target, account, code, verified),
  vault: () => device().vault(),
  addWay: (way: Way, replaced?: string) => device().addWay(way, replaced),
  removeWay: (slot: string) => device().removeWay(slot),
  async onlyMyDevices(ways: Way[]) {
    await device().onlyMyDevices(ways);
    await kept?.save(await device().keys());
  },
  openToServer: () => device().openToServer(),
  restoreServerKey: () => device().restoreServerKey(),
  async replaceKey(ways: Way[]) {
    await device().replaceKey(ways);
    await kept?.save(await device().keys());
  },
};

globalThis.addEventListener("message", async ({ data }: MessageEvent<ToWorker>) => {
  if (data.kind === "answer") {
    waiting.get(data.id)?.(data.answer);
    waiting.delete(data.id);
    return;
  }
  const { id, name, args } = data;
  try {
    const call = calls[name] as (...args: unknown[]) => unknown;
    post({ kind: "done", id, value: await call(...args) });
  } catch (error) {
    const { name: code, message } = error instanceof Error ? error : new Error();
    post({ kind: "failed", id, code, message });
  }
});
