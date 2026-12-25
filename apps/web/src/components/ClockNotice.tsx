import { useClockDrift } from "@web/api/clock";
import { useState } from "react";

export function ClockNotice() {
  const drifted = useClockDrift();
  const [dismissed, setDismissed] = useState(false);
  if (!drifted || dismissed) return null;
  return (
    <div className="toast clock-notice">
      <p role="status">
        Your device clock differs from the server by more than five minutes. Check your date and
        time settings.
      </p>
      <button type="button" className="control" onClick={() => setDismissed(true)}>
        Dismiss
      </button>
    </div>
  );
}
