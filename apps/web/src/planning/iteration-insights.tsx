import type { IterationProgressDto, ViewDto } from "@milestones/contracts";
import { getViewIterationProgress, iterationProgressPageSize } from "@web/api/planning";
import { unauthorized } from "@web/planning/data";
import { useCallback, useEffect, useState } from "react";

type Page = { items: IterationProgressDto[]; total: number };
type Loader = (offset: number, signal: AbortSignal) => Promise<Page>;

export function HostedIterationInsights({
  view,
  filter,
  ready,
  expire,
}: {
  view: ViewDto;
  filter?: string;
  ready: boolean;
  expire: () => void;
}) {
  const load = useCallback(
    (offset: number, signal: AbortSignal) => getViewIterationProgress(view, filter, offset, signal),
    [view, filter]
  );
  const handleError = useCallback(
    (error: unknown) => {
      if (!unauthorized(error)) return false;
      expire();
      return true;
    },
    [expire]
  );
  return <IterationInsights ready={ready} load={load} handleError={handleError} />;
}

export function IterationInsights({
  ready,
  load,
  handleError,
}: {
  ready: boolean;
  load: Loader;
  handleError: (error: unknown) => boolean;
}) {
  const [open, setOpen] = useState(false);
  return (
    <details
      className="view-summary progress-history"
      onToggle={(event) => setOpen(event.currentTarget.open)}
    >
      <summary>Iteration Progress</summary>
      {open && ready && <IterationResults load={load} handleError={handleError} />}
    </details>
  );
}

function IterationResults({
  load,
  handleError,
}: {
  load: Loader;
  handleError: (error: unknown) => boolean;
}) {
  const [offset, setOffset] = useState(0);
  const [page, setPage] = useState<Page | "failed">();
  useEffect(() => {
    const request = new AbortController();
    void load(offset, request.signal).then(
      (data) => {
        if (!request.signal.aborted) setPage(data);
      },
      (error: unknown) => {
        if (!request.signal.aborted && !handleError(error)) setPage("failed");
      }
    );
    return () => request.abort();
  }, [load, handleError, offset]);

  if (page === "failed") return <p role="alert">Couldn’t load iteration progress.</p>;
  if (!page) return <p role="status">Loading iteration progress…</p>;
  if (!page.total) return <p>No iterations have been defined for this project.</p>;
  const move = (offset: number) => {
    setPage(undefined);
    setOffset(offset);
  };
  return (
    <>
      <p>Planned counts matching tasks currently assigned to each iteration.</p>
      <IterationChart items={page.items} />
      {page.total > iterationProgressPageSize && (
        <div className="view-summary-controls">
          <button
            type="button"
            className="control"
            disabled={!offset}
            onClick={() => move(offset - iterationProgressPageSize)}
          >
            Newer
          </button>
          <button
            type="button"
            className="control"
            disabled={offset + iterationProgressPageSize >= page.total}
            onClick={() => move(offset + iterationProgressPageSize)}
          >
            Older
          </button>
        </div>
      )}
    </>
  );
}

function label({ fieldTitle, iteration }: IterationProgressDto) {
  return `${fieldTitle} · ${iteration.name ?? `Iteration ${iteration.ordinal}`}`;
}

function IterationChart({ items }: { items: IterationProgressDto[] }) {
  const max = Math.max(1, ...items.map(({ planned }) => planned));
  return (
    <>
      <ul className="iteration-bars" aria-hidden="true">
        {items.map((row) => (
          <li key={JSON.stringify([row.fieldId, row.iteration.id])}>
            <span>{label(row)}</span>
            <span className="iteration-bar-pair">
              <span
                className="iteration-planned"
                style={{ width: `${(row.planned * 100) / max}%` }}
              />
              <span className="iteration-done" style={{ width: `${(row.done * 100) / max}%` }} />
            </span>
          </li>
        ))}
      </ul>
      <table aria-label="Iteration progress">
        <thead>
          <tr>
            <th scope="col">Iteration</th>
            <th scope="col">Dates</th>
            <th scope="col">Planned</th>
            <th scope="col">Done</th>
          </tr>
        </thead>
        <tbody>
          {items.map((row) => (
            <tr key={JSON.stringify([row.fieldId, row.iteration.id])}>
              <th scope="row">{label(row)}</th>
              <td>
                {row.iteration.firstDate} – {row.iteration.lastDate}
              </td>
              <td>{row.planned}</td>
              <td>{row.done}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </>
  );
}
