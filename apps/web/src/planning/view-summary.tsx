import type { NumberStatsDto, ViewAggregatesDto, ViewDto } from "@milestones/contracts";
import { type AggregateGrouping, getViewAggregates } from "@web/api/planning";
import { unauthorized } from "@web/planning/data";
import { taskStatus } from "@web/planning/lists";
import { useEffect, useState } from "react";

type Props = {
  view: ViewDto;
  filter?: string;
  ready: boolean;
  expire: () => void;
};

export function ViewSummary({ view, filter, ready, expire }: Props) {
  const [selected, setSelected] = useState(false);
  const [groupBy, setGroupBy] = useState<AggregateGrouping>();
  return (
    <div className="view-summary">
      <div className="view-summary-controls">
        <label>
          Summarize
          <select
            value={selected ? "estimate" : ""}
            onChange={(event) => {
              setSelected(event.target.value === "estimate");
              setGroupBy(undefined);
            }}
          >
            <option value="">Off</option>
            <option value="estimate">Estimate</option>
          </select>
        </label>
        {selected && (
          <label>
            Group by
            <select
              value={groupBy ?? ""}
              onChange={(event) => {
                const value = event.target.value;
                setGroupBy(value === "status" || value === "priority" ? value : undefined);
              }}
            >
              <option value="">None</option>
              <option value="status">Status</option>
              <option value="priority">Priority</option>
            </select>
          </label>
        )}
      </div>
      {selected && ready && (
        <SummaryResults
          key={JSON.stringify([view.revision, filter, groupBy])}
          view={view}
          filter={filter}
          groupBy={groupBy}
          expire={expire}
        />
      )}
    </div>
  );
}

function SummaryResults({
  view,
  filter,
  groupBy,
  expire,
}: Omit<Props, "ready"> & {
  groupBy?: AggregateGrouping;
}) {
  const [result, setResult] = useState<ViewAggregatesDto | "failed">();
  useEffect(() => {
    const request = new AbortController();
    void getViewAggregates(view, { filter, groupBy }, request.signal).then(
      (data) => {
        if (!request.signal.aborted) setResult(data);
      },
      (error: unknown) => {
        if (request.signal.aborted) return;
        if (unauthorized(error)) expire();
        else setResult("failed");
      }
    );
    return () => request.abort();
  }, [view, filter, groupBy, expire]);

  if (result === "failed") return <p role="alert">Couldn’t load the summary.</p>;
  if (!result) return <p role="status">Loading summary…</p>;
  return (
    <table aria-label="Estimate summary">
      <thead>
        <tr>
          <th scope="col">Scope</th>
          <th scope="col">Tasks</th>
          <th scope="col">Estimates</th>
          <th scope="col">Sum</th>
          <th scope="col">Average</th>
          <th scope="col">Minimum</th>
          <th scope="col">Maximum</th>
        </tr>
      </thead>
      <tbody>
        <SummaryRow label="Overall" stats={result.overall} />
        {result.groups.map((group) => {
          const label = group.kind === "status" ? taskStatus[group.status] : group.priority;
          return <SummaryRow key={label} label={label} stats={group.stats} />;
        })}
      </tbody>
    </table>
  );
}

const numeric = new Intl.NumberFormat(undefined, { maximumFractionDigits: 20 });

function SummaryRow({ label, stats }: { label: string; stats: NumberStatsDto }) {
  const values = [
    ["tasks", stats.taskCount],
    ["estimates", stats.valueCount],
    ["sum", stats.sum],
    ["average", stats.average],
    ["min", stats.min],
    ["max", stats.max],
  ] as const;
  return (
    <tr>
      <th scope="row" className="capitalize">
        {label}
      </th>
      {values.map(([key, value]) => (
        <td key={key}>{value === null ? "—" : numeric.format(value)}</td>
      ))}
    </tr>
  );
}
