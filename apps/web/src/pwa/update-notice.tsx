import { dismissUpdate, useUpdate } from "@web/pwa/controls";
import { X } from "lucide-react";

export function UpdateNotice() {
  const waiting = useUpdate();
  if (!waiting) return null;

  return (
    <div className="toast">
      <p role="status">
        An update is ready. Save your changes, then close all Milestones tabs and windows before
        reopening.
      </p>
      <button
        type="button"
        className="icon-button"
        aria-label="Dismiss update notice"
        onClick={() => dismissUpdate(waiting)}
      >
        <X size={15} aria-hidden />
      </button>
    </div>
  );
}
