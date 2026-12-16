import { REQUEST_ID_HEADER } from "@milestones/contracts";

type BrowserOptions = {
  body?: object;
  ifMatch?: string;
  signal?: AbortSignal;
};

export function browserFetch(path: string, { body, ifMatch, signal }: BrowserOptions = {}) {
  const headers = new Headers({ [REQUEST_ID_HEADER]: crypto.randomUUID() });
  if (body) {
    headers.set("Content-Type", "application/json");
    headers.set("X-Milestones-CSRF", "1");
    if (ifMatch !== undefined) headers.set("If-Match", ifMatch);
  }
  const timeout = AbortSignal.timeout(20000);
  return fetch(`/web/api${path}`, {
    method: body ? "POST" : "GET",
    headers,
    body: JSON.stringify(body),
    cache: "no-store",
    credentials: "same-origin",
    mode: "same-origin",
    redirect: "error",
    signal: signal ? AbortSignal.any([signal, timeout]) : timeout,
  });
}
