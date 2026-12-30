import "@web/assets/styles/main.css";
import { androidOidcCallback, oidcCallback, oidcStart } from "@web/auth/oidc-paths";
import { passwordEnrollmentPath, passwordRecoveryPath } from "@web/auth/recovery-paths";
import { Session } from "@web/auth/session";
import { ClockNotice } from "@web/components/ClockNotice";
import { UpdateNotice } from "@web/pwa/update-notice";
import NotFoundPage from "@web/routes/not-found/page";
import path from "@web/routes/path";
import { lazy } from "react";
import { Route, Routes } from "react-router-dom";

const RecoveryPage = lazy(() => import("@web/auth/recovery"));
const Android = lazy(() => import("@web/android/page"));
const OidcPage = lazy(() => import("@web/auth/oidc-page"));
const AndroidOidcCallback = lazy(() => import("@web/auth/oidc-android-callback"));
const WorkspacePage = lazy(async () => ({
  default: (await import("@web/workspace/page")).WorkspacePage,
}));

export function AppRouter() {
  // A connected Linux app loads the trusted HTTPS deployment and uses its same-origin session.
  const hosted = globalThis.location?.protocol === "https:";
  const native = (globalThis as { isTauri?: boolean }).isTauri === true;
  const current = globalThis.location?.pathname;
  if (
    (hosted || !native) &&
    (current === passwordRecoveryPath || current === passwordEnrollmentPath)
  )
    return <RecoveryPage administrator={current === passwordEnrollmentPath} />;
  if (!native && current === androidOidcCallback) return <AndroidOidcCallback />;
  if ((hosted || !native) && (current === oidcStart || current === oidcCallback)) {
    return <OidcPage callback={current === oidcCallback} />;
  }
  if (hosted || !native) {
    return (
      <>
        <Session />
        <ClockNotice />
        <UpdateNotice />
      </>
    );
  }
  // Only the Android app enables Tauri's bundled JS API.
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
