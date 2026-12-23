import "@web/assets/styles/main.css";
import { androidOidcCallback, oidcCallback, oidcStart } from "@web/auth/oidc-paths";
import { Session } from "@web/auth/session";
import { iosApp } from "@web/ios/app";
import { UpdateNotice } from "@web/pwa/update-notice";
import NotFoundPage from "@web/routes/not-found/page";
import path from "@web/routes/path";
import { lazy } from "react";
import { Route, Routes } from "react-router-dom";

const Android = lazy(() => import("@web/android/page"));
const Connect = lazy(() => import("@web/ios/connect"));
const OidcPage = lazy(() => import("@web/auth/oidc-page"));
const AndroidOidcCallback = lazy(() => import("@web/auth/oidc-android-callback"));
const WorkspacePage = lazy(async () => ({
  default: (await import("@web/workspace/page")).WorkspacePage,
}));

export function AppRouter() {
  // A connected Linux or iOS app loads the trusted HTTPS deployment and uses its same-origin session.
  const hosted = globalThis.location?.protocol === "https:";
  const native = (globalThis as { isTauri?: boolean }).isTauri === true;
  const current = globalThis.location?.pathname;
  if (!native && current === androidOidcCallback) return <AndroidOidcCallback />;
  if ((hosted || !native) && (current === oidcStart || current === oidcCallback)) {
    return <OidcPage callback={current === oidcCallback} />;
  }
  if (hosted || !native) {
    return (
      <>
        <Session />
        <UpdateNotice />
      </>
    );
  }
  if (iosApp) return <Connect />;
  // Only the Android and iOS apps enable Tauri's bundled JS API.
  if ("__TAURI__" in globalThis) return <Android />;
  return (
    <Routes>
      <Route path={path.home} element={<WorkspacePage />} />
      <Route path="/goals" element={<WorkspacePage />} />
      <Route path="/goals/:goalId" element={<WorkspacePage />} />
      <Route path="/projects/:projectId/:viewId" element={<WorkspacePage />} />
      <Route path="/tasks/:taskId" element={<WorkspacePage />} />
      <Route path="/selection" element={<WorkspacePage />} />
      <Route path={path.notFound} element={<NotFoundPage />} />
    </Routes>
  );
}
