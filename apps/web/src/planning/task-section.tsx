import { ApiError } from "@web/api/errors";
import { sessionEnded } from "@web/api/sharing";
import { type ReactNode, useCallback, useEffect, useRef, useState } from "react";

export function TaskSection({
  title,
  online,
  children,
}: {
  title: string;
  online: boolean;
  children: ReactNode;
}) {
  const [open, setOpen] = useState(false);
  return (
    <details className="dialog-form" onToggle={(event) => setOpen(event.currentTarget.open)}>
      <summary>{title}</summary>
      {open && (online ? children : <p>Reconnect to view this section.</p>)}
    </details>
  );
}

/** Loads one section of the task panel and reloads it after each change. */
export function useSection<Data>(
  read: (signal: AbortSignal) => Promise<Data>,
  expire: () => void,
  explain: (error: unknown) => string | undefined = () => undefined,
  ended: (error: unknown) => boolean = sessionEnded
) {
  const [data, setData] = useState<Data | "failed">();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const pending = useRef<AbortController>(null);

  const load = useCallback(
    async (signal: AbortSignal) => {
      try {
        const next = await read(signal);
        if (!signal.aborted) setData(next);
      } catch (failure) {
        if (signal.aborted) return;
        if (ended(failure)) expire();
        else setData("failed");
      }
    },
    [read, expire, ended]
  );
  useEffect(() => {
    const request = new AbortController();
    void load(request.signal);
    return () => request.abort();
  }, [load]);
  useEffect(() => () => pending.current?.abort(), []);

  async function change(operation: (signal: AbortSignal) => Promise<unknown>) {
    if (pending.current) return false;
    const request = new AbortController();
    const { signal } = request;
    pending.current = request;
    setBusy(true);
    setError("");
    let saved = false;
    try {
      await operation(signal);
      saved = !signal.aborted;
    } catch (failure) {
      if (!signal.aborted) {
        if (ended(failure)) expire();
        else setError(explain(failure) ?? changeError(failure));
      }
    }
    await load(signal);
    pending.current = null;
    if (!signal.aborted) setBusy(false);
    return saved;
  }

  const retry = () => void change(async () => undefined);
  return { data, busy, error, change, retry };
}

function changeError(error: unknown) {
  if (error instanceof ApiError && [404, 412].includes(error.status))
    return "This changed elsewhere. Check it and try again.";
  return "Couldn’t confirm the change. Check it and try again.";
}

export function SectionStatus({
  data,
  name,
  retry,
}: {
  data: unknown;
  name: string;
  retry: () => void;
}) {
  if (data !== "failed") return <p role="status">Loading {name}…</p>;
  return (
    <div className="empty">
      Couldn’t load {name}
      <button type="button" className="control" onClick={retry}>
        Retry
      </button>
    </div>
  );
}
