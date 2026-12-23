import { useOutdated } from "@web/pwa/controls";
import { useState } from "react";

/** Offers a reload to a page that has been open since before an update. It never reloads by itself. */
export function UpdateNotice() {
  const outdated = useOutdated();
  const [dismissed, setDismissed] = useState(false);
  if (!outdated || dismissed) return null;

  return (
    <div className="toast">
      <p role="status">A new version is ready. Save your changes, then reload.</p>
      <button type="button" className="control" onClick={() => window.location.reload()}>
        Reload
      </button>
      <button type="button" className="control" onClick={() => setDismissed(true)}>
        Later
      </button>
    </div>
  );
}
