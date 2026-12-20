import type { AppLinkDto, TaskDto } from "@milestones/contracts";
import { getTaskiesTime } from "@web/api/task-links";
import { unauthorized } from "@web/planning/data";
import { useCallback, useEffect, useState } from "react";

type Props = {
  link: AppLinkDto;
  task: TaskDto;
  owner: string;
  entryCount: number;
  expire: () => void;
};

export function ImportedTaskiesTime(props: Props) {
  const { task, link, owner, expire } = props;
  const load = useCallback(
    (signal: AbortSignal) => getTaskiesTime(task, link, signal, owner),
    [task, link, owner]
  );
  const handleError = useCallback(
    (error: unknown) => {
      if (!unauthorized(error)) return false;
      expire();
      return true;
    },
    [expire]
  );
  return (
    <TaskiesTimeDisclosure entryCount={props.entryCount} load={load} handleError={handleError} />
  );
}

type TimeEntriesLoader = (signal: AbortSignal) => ReturnType<typeof getTaskiesTime>;

export function TaskiesTimeDisclosure({
  entryCount,
  load,
  handleError,
}: {
  entryCount: number;
  load: TimeEntriesLoader;
  handleError: (error: unknown) => boolean;
}) {
  const [open, setOpen] = useState(false);
  return (
    <details onToggle={(event) => setOpen(event.currentTarget.open)}>
      <summary>Imported Taskies Time ({entryCount})</summary>
      {open && <TimeEntries load={load} handleError={handleError} />}
    </details>
  );
}

function duration(milliseconds: bigint) {
  const hours = milliseconds / 3_600_000n;
  const minutes = (milliseconds / 60_000n) % 60n;
  const seconds = (milliseconds / 1_000n) % 60n;
  const fraction = String(milliseconds % 1_000n)
    .padStart(3, "0")
    .replace(/0+$/, "");
  return `${hours}h ${minutes}m ${seconds}${fraction ? `.${fraction}` : ""}s`;
}

function TimeEntries({
  load,
  handleError,
}: {
  load: TimeEntriesLoader;
  handleError: (error: unknown) => boolean;
}) {
  const [entries, setEntries] = useState<Awaited<ReturnType<typeof getTaskiesTime>> | "failed">();
  useEffect(() => {
    const request = new AbortController();
    void load(request.signal).then(
      (data) => {
        if (!request.signal.aborted) setEntries(data);
      },
      (error: unknown) => {
        if (request.signal.aborted) return;
        if (!handleError(error)) setEntries("failed");
      }
    );
    return () => request.abort();
  }, [load, handleError]);
  if (entries === "failed") return <p role="alert">Couldn’t load imported Taskies time.</p>;
  if (!entries) return <p role="status">Loading imported time…</p>;
  const elapsed = entries.reduce((sum, entry) => sum + BigInt(entry.elapsedMs ?? 0), 0n);
  return (
    <>
      <p>
        Recorded in Taskies · {duration(elapsed)} elapsed. Milestones tracked minutes stay separate.
      </p>
      {entries.length === 0 && <p>No time entries in the latest Taskies snapshot.</p>}
      <ul aria-label="Imported Taskies Time Entries">
        {entries.map((entry) => (
          <li key={entry.id}>
            <time dateTime={new Date(entry.startedAt).toISOString()}>
              {new Date(entry.startedAt).toLocaleString()}
            </time>
            {" · "}
            {entry.elapsedMs === null
              ? entry.pausedAt === null
                ? "Running in Taskies"
                : "Paused in Taskies"
              : duration(BigInt(entry.elapsedMs))}
            {entry.note && <p>{entry.note}</p>}
          </li>
        ))}
      </ul>
    </>
  );
}
