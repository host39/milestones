import "@web/assets/styles/main.css";
import NotFoundPage from "@web/routes/not-found/page";
import { WorkspacePage } from "@web/workspace/page";
import { Route, Routes } from "react-router-dom";

export function AppRouter() {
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
