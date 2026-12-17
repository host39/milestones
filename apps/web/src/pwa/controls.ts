import { log } from "@web/logging";
import { useSyncExternalStore } from "react";

type InstallEvent = Event & { prompt: () => Promise<unknown> };

const listeners = new Set<() => void>();
let installEvent: InstallEvent | undefined;
let waiting: ServiceWorker | undefined;
let dismissed: ServiceWorker | undefined;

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

export function useUpdate() {
  return useSyncExternalStore(subscribe, () => (waiting === dismissed ? undefined : waiting));
}

export function dismissUpdate(worker: ServiceWorker) {
  dismissed = worker;
  notify();
}

function watch(registration: ServiceWorkerRegistration) {
  function check() {
    const candidate = registration.waiting;
    const next =
      registration.active && candidate !== registration.active && candidate?.state === "installed"
        ? candidate
        : undefined;
    if (waiting === next) return;
    waiting?.removeEventListener("statechange", check);
    waiting = next;
    waiting?.addEventListener("statechange", check);
    notify();
  }

  function watchInstall() {
    registration.installing?.addEventListener("statechange", check);
    check();
  }

  registration.addEventListener("updatefound", watchInstall);
  navigator.serviceWorker.addEventListener("controllerchange", check);
  watchInstall();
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
  void navigator.serviceWorker
    .register("/pwa-worker.js", { scope: "/", updateViaCache: "none" })
    .then(watch)
    .catch(() => log("warn", "web.pwa.registration.failed"));
}
