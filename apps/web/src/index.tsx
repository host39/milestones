import { ErrorBoundary } from "@web/components/Error/ErrorBoundary";
import { DefaultLoading } from "@web/components/Suspense/DefaultLoading";
import { log } from "@web/logging";
import { AppRouter } from "@web/routes";
import React, { Suspense } from "react";
import ReactDOM from "react-dom/client";
import { HashRouter } from "react-router-dom";

const rootEl = document.getElementById("root");
if (rootEl) {
  const root = ReactDOM.createRoot(rootEl);
  root.render(
    <React.StrictMode>
      <HashRouter>
        <ErrorBoundary>
          <Suspense fallback={<DefaultLoading />}>
            <AppRouter />
          </Suspense>
        </ErrorBoundary>
      </HashRouter>
    </React.StrictMode>
  );
}

if (
  import.meta.env.PROD &&
  window.isSecureContext &&
  (globalThis as { isTauri?: boolean }).isTauri !== true &&
  "serviceWorker" in navigator
) {
  void navigator.serviceWorker
    .register("/pwa-worker.js", { scope: "/", updateViaCache: "none" })
    .catch(() => log("warn", "web.pwa.registration.failed"));
}
