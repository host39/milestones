import { REQUEST_ID_HEADER } from "@milestones/contracts";
import { checkClock } from "@web/api/clock";

export type BrowserOptions = {
  method?: "POST" | "PATCH" | "PUT" | "DELETE";
  /** A text is JSON already. */
  body?: object | string;
  ifMatch?: string;
  fieldRevision?: string;
  /** Local to the unlocked device. Only the engine can check this invitation. */
  confirmedContact?: string;
  signal?: AbortSignal;
  owner?: string;
  timeoutMs?: number;
};

/** Answers in place of the server, or leaves the request to it with `undefined`. */
export type Device = (path: string, options: BrowserOptions) => Promise<Response> | undefined;

let device: Device | undefined;
const local = new WeakSet<Response>();

/** Use the source of this reply, even if the account changed while it was loading. */
export function answeredLocally(response: Response) {
  return local.has(response);
}

/** Lets an unlocked encrypted account answer its own planning requests. */
export function answerWith(next: Device | undefined) {
  device = next;
}

/** Whether this page has an unlocked device engine. */
export function hasDevice() {
  return device !== undefined;
}

export async function browserFetch(path: string, options: BrowserOptions = {}) {
  const answer = device?.(path, options);
  if (answer) {
    const response = await answer;
    local.add(response);
    return response;
  }
  if (options.confirmedContact) throw new Error("Unlock the account to confirm this invitation.");
  return serverFetch(path, options);
}

export async function serverFetch(
  path: string,
  { method, body, ifMatch, fieldRevision, signal, owner, timeoutMs = 20000 }: BrowserOptions = {}
) {
  const requestMethod = method ?? (body ? "POST" : "GET");
  const headers = new Headers({ [REQUEST_ID_HEADER]: crypto.randomUUID() });
  if (owner) headers.set("X-Milestones-Owner", owner);
  const upload = body instanceof Blob || body instanceof FormData;
  if (body && !upload) headers.set("Content-Type", "application/json");
  if (requestMethod !== "GET") {
    headers.set("X-Milestones-CSRF", "1");
    if (ifMatch !== undefined) headers.set("If-Match", ifMatch);
    if (fieldRevision !== undefined) headers.set("X-Field-Revision", fieldRevision);
  }
  const timeout = AbortSignal.timeout(timeoutMs);
  const started = performance.now();
  const response = await fetch(`/web/api${path}`, {
    method: requestMethod,
    headers,
    body: upload || typeof body === "string" ? body : JSON.stringify(body),
    cache: "no-store",
    credentials: "same-origin",
    mode: "same-origin",
    redirect: "error",
    signal: signal ? AbortSignal.any([signal, timeout]) : timeout,
  });
  checkClock(path, response, performance.now() - started);
  return response;
}
