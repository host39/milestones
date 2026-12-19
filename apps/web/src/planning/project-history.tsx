import type { ProjectProgressSampleDto } from "@milestones/contracts";
import { getProjectProgressHistory } from "@web/api/planning";
import { unauthorized } from "@web/planning/data";
import { useEffect, useState } from "react";

type HistoryAccess = {
  project: string;
  owner: string;
  expire: () => void;
};

export function ProjectHistory({
  ready,
  ...access
}: HistoryAccess & {
  ready: boolean;
}) {
  const [open, setOpen] = useState(false);
  return (
    <details
      className="view-summary progress-history"
      onToggle={(event) => setOpen(event.currentTarget.open)}
    >
      <summary>Project Progress History</summary>
      {open && ready && <RecordedHistory {...access} />}
    </details>
  );
}

function RecordedHistory({ project, owner, expire }: HistoryAccess) {
  const [samples, setSamples] = useState<ProjectProgressSampleDto[] | "failed">();
  useEffect(() => {
    const request = new AbortController();
    void getProjectProgressHistory(project, owner, request.signal).then(
      (data) => {
        if (!request.signal.aborted) setSamples(data);
      },
      (error: unknown) => {
        if (request.signal.aborted) return;
        if (unauthorized(error)) expire();
        else setSamples("failed");
      }
    );
    return () => request.abort();
  }, [project, owner, expire]);

  if (samples === "failed") return <p role="alert">Couldn’t load progress history.</p>;
  if (!samples) return <p role="status">Loading progress history…</p>;
  if (!samples.length) return <p>No project observations have been recorded yet.</p>;
  return (
    <>
      <p>Whole-project task counts recorded in UTC.</p>
      <HistoryChart samples={samples} />
      <table aria-label="Recorded project progress">
        <thead>
          <tr>
            <th scope="col">Date</th>
            <th scope="col">Total Tasks</th>
            <th scope="col">Done</th>
          </tr>
        </thead>
        <tbody>
          {samples.map(({ day, progress }) => (
            <tr key={day}>
              <th scope="row">{day}</th>
              <td>{progress.total}</td>
              <td>{progress.done}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </>
  );
}

function HistoryChart({ samples }: { samples: ProjectProgressSampleDto[] }) {
  const first = samples[0].day;
  const last = samples[samples.length - 1].day;
  const start = Date.parse(first);
  const span = (Date.parse(last) - start) / 86_400_000;
  const width = 640;
  const height = 120;
  const step = width / (span + 1);
  const bar = Math.min(step * 0.7, 18);
  const ceiling = Math.max(1, ...samples.map(({ progress }) => progress.total));
  return (
    <div aria-hidden="true">
      <div className="progress-history-key">
        <span>Total Tasks</span>
        <span>Done</span>
      </div>
      <svg viewBox={`0 0 ${width} ${height}`} className="progress-history-chart" aria-hidden="true">
        {samples.map(({ day, progress }) => {
          const position = ((Date.parse(day) - start) / 86_400_000 + 0.5) * step - bar / 2;
          const total = (progress.total / ceiling) * (height - 2);
          const done = (progress.done / ceiling) * (height - 2);
          return (
            <g key={day}>
              <rect
                className="progress-history-total"
                x={position}
                y={height - total}
                width={bar}
                height={total}
              />
              <rect
                className="progress-history-done"
                x={position}
                y={height - done}
                width={bar}
                height={done}
              />
            </g>
          );
        })}
      </svg>
      <div className="progress-history-dates">
        <span>{first}</span>
        {last !== first && <span>{last}</span>}
      </div>
    </div>
  );
}
