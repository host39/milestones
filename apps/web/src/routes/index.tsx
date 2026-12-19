import "@web/assets/styles/main.css";
import { Session } from "@web/auth/session";
import { UpdateNotice } from "@web/pwa/update-notice";
import NotFoundPage from "@web/routes/not-found/page";
import { lazy } from "react";
import { Route, Routes } from "react-router-dom";

const Android = lazy(() => import("@web/android/page"));
const WorkspacePage = lazy(async () => ({
  default: (await import("@web/workspace/page")).WorkspacePage,
}));

export function AppRouter() {
  // A connected Linux app loads the trusted HTTPS deployment and uses its same-origin session.
  const hosted = globalThis.location?.protocol === "https:";
  if (hosted || (globalThis as { isTauri?: boolean }).isTauri !== true) {
    return (
      <>
        <Session />
        <UpdateNotice />
      </>
    );
  }
  // Only the Android app enables Tauri's bundled JS API.
  if ("__TAURI__" in globalThis) return <Android />;
  return (
    <Routes>
      <Route path="/" element={<WorkspacePage />} />
      <Route path="/goals" element={<WorkspacePage />} />
      <Route path="/goals/:goalId" element={<WorkspacePage />} />
      <Route path="/projects/:projectId/:viewId" element={<WorkspacePage />} />
      <Route path="/tasks/:taskId" element={<WorkspacePage />} />
      <Route path="/selection" element={<WorkspacePage />} />
      <Route path="*" element={<NotFoundPage />} />
    </Routes>
  );
}
