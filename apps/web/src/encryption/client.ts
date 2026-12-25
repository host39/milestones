import { type EncryptionDto, encryptionSchema, errorResponseSchema } from "@milestones/contracts";
import type { Account, Answer, Input, Secret, Vault, Way } from "@milestones/wasm";
import { authRoutes, detailsResponseSchema } from "@rsauth/contracts";
import { answerWith, type BrowserOptions, type Device, serverFetch } from "@web/api/browser";
import { readError } from "@web/api/errors";
import { dropKept, dropKeys } from "@web/encryption/storage";
import type { Calls, FromWorker, ToWorker } from "@web/encryption/worker";
import { log } from "@web/logging";
import { purgeHome } from "@web/planning/home-cache";

export class EncryptionError extends Error {
  constructor(
    readonly code: string,
    message: string
  ) {
    super(message);
  }
}

type Name = keyof Calls;
type Result<N extends Name> = Awaited<ReturnType<Calls[N]>>;

const apiPrefix = "/api";
const transferTimeoutMs = 10 * 60 * 1000;
const statusBody = detailsResponseSchema(encryptionSchema);
/** The server's own routes, which hold nothing from the account's records. */
const serverPaths = ["/v1/sealed", "/v1/changes", "/v1/ai/provider", "/v1/ai/chat"];
/** The device has to be unlocked again, or encryption is off now. */
const lockingCodes = [
  "ENCRYPTION_LOCKED",
  "ENCRYPTION_OFF",
  "ENCRYPTION_ROLLBACK",
  "ACCOUNT_NOT_ENCRYPTED",
];

let connection: ReturnType<typeof connect> | undefined;
let unlocked: Account | undefined;
let onSwitched: (() => void) | undefined;
let onSaving: ((size: number) => void) | undefined;
/** The account changes between its two forms, so neither one can be read. */
let switching = false;

export function isSwitching() {
  return switching;
}

/** Calls `listener` when the device locked itself, or encryption was turned on or off here. */
export function whenSwitched(listener: (() => void) | undefined) {
  onSwitched = listener;
}

/** The size of an encrypted edit that is still in flight, or zero when it ends. */
export function whenSaving(listener: (size: number) => void) {
  onSaving = listener;
  return () => {
    if (onSaving === listener) onSaving = undefined;
  };
}

export function isUnlocked(account: string) {
  return unlocked?.id === account;
}

/** Whether the path is about the account's records, which only a device can answer. */
function isPlanning(path: string) {
  const route = path.split("?")[0];
  return route.startsWith("/v1/") && !serverPaths.includes(route);
}

/** Keeps what the page still sends from the server, which could read it. */
const refuse: Device = (path) =>
  isPlanning(path)
    ? Promise.resolve(
        Response.json({ error: "Your data is locked.", code: "ENCRYPTION_LOCKED" }, { status: 409 })
      )
    : undefined;

/** Forgets the keys and every record that was read. */
export function lock() {
  if (unlocked) answerWith(refuse);
  connection?.close();
  connection = undefined;
  unlocked = undefined;
}

function lockItself() {
  if (switching) return;
  lock();
  onSwitched?.();
}

async function switchForm(work: () => Promise<void>) {
  switching = true;
  try {
    await work();
  } finally {
    switching = false;
  }
}

async function send(method: string, path: string, body: Input): Promise<Answer | undefined> {
  // The engine serializes edits. The sealed JSON has only ASCII fields and base64url values.
  const saving = path === "/api/v1/sealed/changes" || path === "/api/v1/sealed/restore";
  const notify = saving && typeof body === "string" ? onSaving : undefined;
  const size = body?.length ?? 0;
  const timer = notify && setTimeout(() => notify(size), 500);
  try {
    const response = await serverFetch(path.slice(apiPrefix.length), {
      method: method === "GET" ? undefined : (method as BrowserOptions["method"]),
      body:
        body instanceof Uint8Array
          ? new Blob([body as Uint8Array<ArrayBuffer>], { type: "application/octet-stream" })
          : body,
      timeoutMs: transferTimeoutMs,
    });
    const headers = JSON.stringify([...response.headers]);
    return [response.status, headers, new Uint8Array(await response.arrayBuffer())];
  } catch {
    return;
  } finally {
    clearTimeout(timer);
    notify?.(0);
  }
}

function connect() {
  const worker = new Worker(new URL("@web/encryption/worker.ts", import.meta.url), {
    type: "module",
    name: "encryption",
  });
  const waiting = new Map<
    number,
    { resolve: (value: unknown) => void; reject: (error: Error) => void }
  >();
  let calls = 0;
  let isClosed = false;
  const post = (message: ToWorker, transfer: Transferable[] = []) =>
    worker.postMessage(message, transfer);
  const close = () => {
    isClosed = true;
    worker.terminate();
    for (const { reject } of waiting.values())
      reject(new EncryptionError("ENCRYPTION_LOCKED", "Your data is locked."));
    waiting.clear();
  };
  const failed = (event: Event) => {
    log("error", "web.encryption.worker.failed", {
      error: event instanceof ErrorEvent ? event.message : event.type,
    });
    switching = false;
    lockItself();
  };
  worker.onerror = worker.onmessageerror = failed;
  worker.onmessage = async ({ data }: MessageEvent<FromWorker>) => {
    if (data.kind === "send") {
      const answer = await send(data.method, data.path, data.body);
      if (!isClosed) post({ kind: "answer", id: data.id, answer }, answer && [answer[2].buffer]);
      return;
    }
    const call = waiting.get(data.id);
    waiting.delete(data.id);
    if (data.kind === "done") call?.resolve(data.value);
    else call?.reject(new EncryptionError(data.code, data.message));
  };
  function request<N extends Name>(name: N, ...args: Parameters<Calls[N]>) {
    return new Promise<Result<N>>((resolve, reject) => {
      if (isClosed) return reject(new EncryptionError("ENCRYPTION_LOCKED", "Your data is locked."));
      const id = ++calls;
      waiting.set(id, { resolve: (value) => resolve(value as Result<N>), reject });
      post({ kind: "call", id, name, args });
    });
  }
  // The worker cannot reach the server, so the page brings its module.
  const module = new URL("@milestones/wasm/module.wasm", import.meta.url);
  const ready = fetch(module).then(async (response) => {
    if (!response.ok) throw new EncryptionError("OFFLINE", "The server cannot be reached.");
    await request("load", await response.arrayBuffer());
  });
  async function call<N extends Name>(name: N, ...args: Parameters<Calls[N]>) {
    await ready;
    return request(name, ...args);
  }
  return { close, call };
}

/** Runs something in the worker of the unlocked or soon to be unlocked account. */
export async function call<N extends Name>(name: N, ...args: Parameters<Calls[N]>) {
  connection ??= connect();
  const used = connection;
  try {
    return await used.call(name, ...args);
  } catch (error) {
    if (error instanceof EncryptionError) {
      if (unlocked && used === connection && lockingCodes.includes(error.code)) lockItself();
      throw error;
    }
    if (used === connection) lock();
    throw new EncryptionError("OFFLINE", "The server cannot be reached.");
  }
}

function abortable<T>(work: Promise<T>, signal: AbortSignal | undefined) {
  if (!signal) return work;
  return new Promise<T>((resolve, reject) => {
    const abort = () => reject(signal.reason);
    if (signal.aborted) return abort();
    signal.addEventListener("abort", abort, { once: true });
    work.then(resolve, reject).finally(() => signal.removeEventListener("abort", abort));
  });
}

function respond([status, headers, body]: Answer, account: string) {
  const response = new Response([204, 304].includes(status) ? null : body, {
    status,
    headers: JSON.parse(headers) as [string, string][],
  });
  response.headers.set("X-Milestones-Owner", account);
  if (!response.ok) {
    const data = errorResponseSchema.safeParse(JSON.parse(new TextDecoder().decode(body))).data;
    if (data?.code && lockingCodes.includes(data.code)) lockItself();
  }
  return response;
}

async function chat(account: string, path: string, options: BrowserOptions) {
  const asked = await call("chat", apiPrefix + path, JSON.stringify(options.body ?? null));
  if (asked.length === 3) return respond(asked, account);
  const [to, body] = asked;
  return serverFetch(to.slice(apiPrefix.length), { ...options, body });
}

function deviceHeaders({ ifMatch, fieldRevision, confirmedContact }: BrowserOptions) {
  const headers: [string, string][] = [];
  if (ifMatch !== undefined) headers.push(["if-match", ifMatch]);
  if (fieldRevision !== undefined) headers.push(["x-field-revision", fieldRevision]);
  if (confirmedContact) headers.push(["x-confirmed-contact", confirmedContact]);
  return headers;
}

function deviceOf(account: string) {
  async function ask(path: string, options: BrowserOptions) {
    const { body } = options;
    if (body instanceof FormData) {
      const file = [...body.values()].find((value) => value instanceof File);
      if (!file) throw new Error();
      return respond(await call("upload", apiPrefix + path, file), account);
    }
    const headers = deviceHeaders(options);
    const input = body && (typeof body === "string" ? body : JSON.stringify(body));
    const method = options.method ?? (body ? "POST" : "GET");
    return respond(await call("request", method, apiPrefix + path, headers, input), account);
  }
  return (path: string, options: BrowserOptions) => {
    if (!isPlanning(path)) return;
    const route = path.split("?")[0];
    const isChat = route.startsWith("/v1/ai/") && route.endsWith("/chat");
    const answer = isChat ? chat(account, path, options) : ask(path, options);
    return abortable(answer, options.signal);
  };
}

const memoryPrefix = "milestones.encryption.";

/** What this browser remembers of an encrypted account, also after signing out. */
type Memory = { username: string; seen?: string };

function memories(): [string, Memory][] {
  try {
    return Object.keys(localStorage)
      .filter((key) => key.startsWith(memoryPrefix))
      .map((key) => [key, JSON.parse(localStorage.getItem(key) ?? "")]);
  } catch {
    return [];
  }
}

function recall(account: string) {
  return memories().find(([key]) => key === memoryPrefix + account)?.[1];
}

const nameKey = "milestones.sign-in";
let typedName: string | undefined;

/**
 * The name that the person typed to sign in, or nothing for another way to sign in. The server
 * says which account that is, and could name one that is not encrypted.
 */
export function rememberName(username?: string) {
  typedName = username?.trim().toLowerCase();
  try {
    localStorage.removeItem(nameKey);
  } catch {
    // Without storage, nothing is remembered of the account either.
  }
  if (memories().some(([, memory]) => memory.username === typedName)) keepName();
}

/** Keeps the name across reloads, only for an account that was encrypted. */
function keepName() {
  try {
    if (typedName) localStorage.setItem(nameKey, typedName);
  } catch {
    // The name counts until the page is closed.
  }
}

function nameOf({ username }: Account) {
  try {
    return typedName ?? localStorage.getItem(nameKey) ?? username.toLowerCase();
  } catch {
    return username.toLowerCase();
  }
}

function memoriesOf(account: Account) {
  const names = [account.username.toLowerCase(), nameOf(account)];
  return memories().filter(
    ([key, { username }]) => key === memoryPrefix + account.id || names.includes(username)
  );
}

function remember(account: Account, seen?: string) {
  const memory: Memory = { username: nameOf(account), seen };
  try {
    localStorage.setItem(memoryPrefix + account.id, JSON.stringify(memory));
    keepName();
  } catch {
    // Without storage, only the server's word says that the account is encrypted.
  }
}

/** Whether this browser saw the account encrypted, whatever ID the server gives it now. */
export function wasEncrypted(account: Account) {
  return memoriesOf(account).length > 0;
}

/** Only when the person says that encryption is off. The account ID may have changed. */
export async function forgetEncryption(account: Account) {
  const memories = memoriesOf(account);
  const ids = new Set([account.id, ...memories.map(([key]) => key.slice(memoryPrefix.length))]);
  const removed = await Promise.all([...ids].map(forget));
  if (!removed.every(Boolean)) throw new Error("Could not clear the encrypted cache.");
  for (const [key] of memories) localStorage.removeItem(key);
  localStorage.removeItem(nameKey);
}

/** Only when the person says that the server was restored from a backup. */
export function forgetSeen(account: Account) {
  remember(account);
}

/** Lets nothing readable out until the account is unlocked. */
export function requireKey(account: Account) {
  if (!recall(account.id)) remember(account);
  answerWith(refuse);
}

/** Lets the server answer for an account that is not encrypted. */
export function trustServer() {
  answerWith(undefined);
}

function activate(account: Account, seen: string) {
  remember(account, seen);
  unlocked = account;
  answerWith(deviceOf(account.id));
}

export async function readStatus(owner: string): Promise<EncryptionDto> {
  const response = await serverFetch("/v1/sealed", { owner });
  if (!response.ok) throw await readError(response);
  const status = statusBody.parse(await response.json()).data;
  if (status.encrypted) await purgeHome(owner);
  return status;
}

/** The vault with its ways to unlock, or nothing for an account without one. */
export async function readVault(): Promise<Vault | undefined> {
  const response = await serverFetch(authRoutes.vault);
  if (response.status === 404) return;
  if (!response.ok) throw await readError(response);
  // The engine checks it.
  const { data }: { data: Vault } = await response.json();
  return data;
}

/**
 * Without a secret, with the keys that this browser kept. Answers whether the account is
 * encrypted, which it is not yet when turning encryption on was interrupted, or nothing when no
 * keys were kept. Only an answer of `true` lets the device answer for the account.
 */
export async function unlock(account: Account, vault: Vault, secret?: Secret) {
  const opened = await call("open", account, vault, secret, recall(account.id)?.seen);
  if (opened?.encrypted) activate(account, opened.seen);
  return opened?.encrypted;
}

export async function turnOn(account: Account, ways: Way[]) {
  await switchForm(async () => activate(account, await call("start", account, ways)));
  onSwitched?.();
}

/** Continues after an interruption, once unlocked. */
export async function continueTurningOn(account: Account) {
  await switchForm(async () => {
    await call("enable");
    activate(account, await call("sync"));
  });
  onSwitched?.();
}

export async function turnOff(account: Account) {
  await switchForm(async () => {
    await call("disable");
  });
  lock();
  try {
    await forgetEncryption(account);
  } finally {
    onSwitched?.();
  }
}

export async function replaceKey(account: Account, ways: Way[]) {
  remember(account, await call("replaceKey", ways));
}

/** Reads what other devices changed, before the page reads its data again. */
export async function synchronize() {
  const account = unlocked;
  if (!account) return;
  try {
    remember(account, await call("sync"));
  } catch {
    // The next change of the server tries again.
  }
}

/** Removes what this browser kept of the account's records and keys. */
export async function forget(account: string) {
  const results = await Promise.allSettled([dropKeys(account), dropKept(account)]);
  return results.every((result) => result.status === "fulfilled");
}

export async function saveFile(path: string) {
  saveCopy(await call("download", apiPrefix + path));
}

export async function saveRetainedGoalAttachment(id: string) {
  saveCopy(await call("downloadRetainedGoalAttachment", id));
}

function saveCopy([name, type, bytes]: Result<"download">) {
  const url = URL.createObjectURL(new Blob([bytes], { type }));
  const link = document.createElement("a");
  link.href = url;
  link.download = name;
  link.click();
  window.setTimeout(() => URL.revokeObjectURL(url), 60_000);
}

export type {
  Account,
  KeyCheck,
  Problem,
  RetainedGoalAttachment,
  Slot,
  Vault,
  Way,
} from "@milestones/wasm";
