export type PlanningAvailability = {
  status: "offline" | "reconnecting";
  retry?: () => void;
};

export type PlanningWriteAccess = {
  availability?: PlanningAvailability;
  canWrite: () => boolean;
};

export function ConnectionStatus({ availability }: { availability?: PlanningAvailability }) {
  if (!availability) return null;
  const { status, retry } = availability;
  return (
    <div>
      <p role="status">
        {status === "offline"
          ? "Offline. Changes are unavailable."
          : "Reconnecting. Changes are unavailable."}
      </p>
      {retry && (
        <button type="button" className="control" onClick={retry}>
          Retry Connection
        </button>
      )}
    </div>
  );
}

export function planningAvailability(
  phase: "offline" | "checking" | "verified",
  reconnecting: boolean,
  recheck: () => void,
  refresh: () => void
): PlanningAvailability | undefined {
  if (phase === "offline") return { status: "offline" };
  if (!reconnecting) return;
  return { status: "reconnecting", retry: phase === "checking" ? recheck : refresh };
}
