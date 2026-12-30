import { captureRecoveryLanding } from "@web/auth/recovery-paths";
import { ErrorBoundary } from "@web/components/Error/ErrorBoundary";
import { DefaultLoading } from "@web/components/Suspense/DefaultLoading";
import { startPwa } from "@web/pwa/controls";
import { AppRouter } from "@web/routes";
import React, { Suspense } from "react";
import ReactDOM from "react-dom/client";
import { HashRouter } from "react-router-dom";

captureRecoveryLanding();
window.addEventListener("hashchange", captureRecoveryLanding);
startPwa();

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
