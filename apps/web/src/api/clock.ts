import { authRoutes } from "@rsauth/contracts";
import { useSyncExternalStore } from "react";

const listeners = new Set<() => void>();
let drifted = false;

/** Ignore cached or slow responses. The server date is a hint, never a source of edit times. */
export function checkClock(path: string, response: Response, elapsedMs: number) {
  if (!response.ok || (path !== authRoutes.me && path !== "/v1/sealed" && path !== "/v1/changes"))
    return;
  const date = response.headers.get("Date");
  if (!date || elapsedMs > 30_000 || Number(response.headers.get("Age")) > 0) return;
  const server = Date.parse(date);
  if (!Number.isFinite(server)) return;
  const next = Math.abs(Date.now() - server) > 5 * 60_000;
  if (next === drifted) return;
  drifted = next;
  for (const listener of listeners) listener();
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function useClockDrift() {
  return useSyncExternalStore(subscribe, () => drifted);
}
