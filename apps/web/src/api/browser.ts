import { REQUEST_ID_HEADER } from "@milestones/contracts";

export type BrowserOptions = {
  method?: "POST" | "PATCH" | "PUT" | "DELETE";
  body?: object;
  ifMatch?: string;
  fieldRevision?: string;
  signal?: AbortSignal;
  owner?: string;
  timeoutMs?: number;
};

export function browserFetch(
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
  return fetch(`/web/api${path}`, {
    method: requestMethod,
    headers,
    body: upload ? body : JSON.stringify(body),
    cache: "no-store",
    credentials: "same-origin",
    mode: "same-origin",
    redirect: "error",
    signal: signal ? AbortSignal.any([signal, timeout]) : timeout,
  });
}
