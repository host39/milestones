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
  newRecoveryKey,
  type RetainedGoalAttachment,
  type Secret,
  unlockOptions,
  type Vault,
  type Way,
} from "@milestones/wasm";
import { dropKeys, keepKeys, keptKeys, recordCache } from "@web/encryption/storage";

// The worker that holds the keys has no network access of its own. The page sends its requests,
// and only sealed records are in them.

export type ToWorker =
  | { kind: "call"; id: number; name: keyof Calls; args: unknown[] }
  | { kind: "answer"; id: number; answer: Answer | undefined };
export type FromWorker =
  | { kind: "done"; id: number; value: unknown }
  | { kind: "failed"; id: number; code: string; message: string }
  | { kind: "send"; id: number; method: string; path: string; body: Input };
export type Calls = typeof calls;

const waiting = new Map<number, (answer: Answer | undefined) => void>();
let requests = 0;
let owner = "";
let unlocked: Device | undefined;

function post(message: FromWorker) {
  globalThis.postMessage(message);
}

function host(account: string): Host {
  return {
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

const calls = {
  async load(module: ArrayBuffer) {
    await load(module);
  },
  newRecoveryKey,
  unlockOptions,
  createOptions,
  confirmOptions,

  async start(account: Account, ways: Way[]) {
    owner = account.id;
    unlocked = await Device.start(host(owner), account, ways);
    return unlocked.seen();
  },
  /** Without a secret, with the keys that this browser kept. Answers nothing without those. */
  async open(account: Account, vault: Vault, secret: Secret | undefined, seen?: string) {
    owner = account.id;
    let given = secret;
    if (!given) {
      const keys = await keptKeys(owner);
      if (!keys) return;
      given = { kind: "kept", keys };
    }
    const next = await Device.open(host(owner), account, vault, given, seen);
    unlocked = next;
    return { seen: await next.seen(), encrypted: await next.isEncrypted() };
  },
  async stay(isOn: boolean) {
    if (isOn) await keepKeys(owner, device().keys());
    else await dropKeys(owner);
  },
  async isStaying() {
    return (await keptKeys(owner)) !== undefined;
  },

  async sync() {
    await device().sync();
    return device().seen();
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
  async restoreBackup(file: File, password?: string, replacement?: string) {
    return device().restoreBackup(await readBackup(file), password, replacement);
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
  enable: () => device().enable(),
  disable: () => device().disable(),
  async replaceKey(ways: Way[]) {
    await device().replaceKey(ways);
    if (await keptKeys(owner)) await keepKeys(owner, device().keys());
    return device().seen();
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
