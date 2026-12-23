import { log } from "@web/logging";
import { useSyncExternalStore } from "react";

type InstallEvent = Event & { prompt: () => Promise<unknown> };

const listeners = new Set<() => void>();
let installEvent: InstallEvent | undefined;
let outdated = false;
/** How often a page that stays open asks for a new release, at most. */
const CHECK_INTERVAL = 60 * 60 * 1000;

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

function notify() {
  for (const listener of listeners) listener();
}

function clearInstall() {
  installEvent = undefined;
  notify();
}

async function install() {
  const event = installEvent;
  if (!event) return;
  clearInstall();
  try {
    await event.prompt();
  } catch {
    log("warn", "web.pwa.prompt.failed");
  }
}

export function useInstall() {
  return useSyncExternalStore(subscribe, () => installEvent) ? install : undefined;
}

/** Whether the server has a newer release than this page. A reload brings it. */
export function useOutdated() {
  return useSyncExternalStore(subscribe, () => outdated);
}

/** The worker names the scripts and styles of the release it just saved. */
function compare({ data }: MessageEvent) {
  if (data?.type !== "release") return;
  const loaded = [...document.querySelectorAll("script[src], link[rel=stylesheet]")].map((tag) =>
    tag.getAttribute(tag instanceof HTMLScriptElement ? "src" : "href")
  );
  const next = !data.entries.every((entry: string) => loaded.includes(entry));
  if (next === outdated) return;
  outdated = next;
  notify();
}

function checkWhenVisible(registration: ServiceWorkerRegistration) {
  let checked = Date.now();
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState !== "visible" || Date.now() - checked < CHECK_INTERVAL) return;
    checked = Date.now();
    registration.update().catch(() => undefined);
  });
}

export function startPwa() {
  if (
    !import.meta.env.PROD ||
    !window.isSecureContext ||
    (globalThis as { isTauri?: boolean }).isTauri === true ||
    !("serviceWorker" in navigator)
  )
    return;

  window.addEventListener("beforeinstallprompt", (event) => {
    if (!("prompt" in event) || typeof event.prompt !== "function") return;
    event.preventDefault();
    installEvent = event as InstallEvent;
    notify();
  });
  window.addEventListener("appinstalled", clearInstall);
  navigator.serviceWorker.addEventListener("message", compare);
  void navigator.serviceWorker
    .register("/pwa-worker.js", { scope: "/", updateViaCache: "none" })
    .then(checkWhenVisible)
    .catch(() => log("warn", "web.pwa.registration.failed"));
}
