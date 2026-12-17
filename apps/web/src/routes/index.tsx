import "@web/assets/styles/main.css";
import { Session } from "@web/auth/session";
import { UpdateNotice } from "@web/pwa/update-notice";
import NotFoundPage from "@web/routes/not-found/page";
import { lazy } from "react";
import { Route, Routes } from "react-router-dom";

const WorkspacePage = lazy(async () => ({
  default: (await import("@web/workspace/page")).WorkspacePage,
}));

export function AppRouter() {
  // The native shells still run the local sample workspace.
  if ((globalThis as { isTauri?: boolean }).isTauri !== true) {
    return (
      <>
        <Session />
        <UpdateNotice />
      </>
    );
  }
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
