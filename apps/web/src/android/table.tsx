import {
  type Account,
  type EditTarget,
  readTableAggregates,
  type SavedTable,
} from "@web/android/api";
import type { AggregateGrouping } from "@web/api/planning";
import { AggregateDisplay, type ChartMetric } from "@web/planning/aggregate-display";
import { taskPriority, taskStatus } from "@web/planning/lists";
import { sortFields } from "@web/planning/view-sort";
import { StatusPill } from "@web/workspace/controls";
import { formatDate } from "@web/workspace/model";
import { useEffect, useRef, useState } from "react";

export function ProjectTable({
  account,
  table,
  busy,
  edit,
  sessionError,
}: {
  account: Account;
  table: SavedTable;
  busy: boolean;
  edit: (target: EditTarget) => void;
  sessionError: (error: unknown) => boolean;
}) {
  const { view, items } = table;
  const heading = useRef<HTMLHeadingElement>(null);
  useEffect(() => heading.current?.focus(), []);
  const sort = view.sort.map(
    ({ field, direction }) =>
      `${sortFields[field]} (${direction === "asc" ? "Ascending" : "Descending"})`
  );
  return (
    <section aria-label={view.title} className="reader-table">
      <h2 ref={heading} tabIndex={-1}>
        {view.title}
      </h2>
      <dl className="reader-table-fields">
        <div>
          <dt>Saved Filter</dt>
          <dd>{view.filter || "All Tasks"}</dd>
        </div>
        <div>
          <dt>Sort Order</dt>
          <dd>{sort.length ? sort.join(", ") : "Manual"}</dd>
        </div>
      </dl>
      <TableInsights account={account} view={view} ready={!busy} sessionError={sessionError} />
      {items.length === 0 && <p className="empty">No tasks match this view.</p>}
      {items.map((row) => (
        <article className="task-card reader-table-card" key={row.id}>
          <h3>{row.title}</h3>
          <dl className="reader-table-fields">
            <div>
              <dt>Status</dt>
              <dd>
                <StatusPill status={taskStatus[row.status]} />
              </dd>
            </div>
            <div>
              <dt>Priority</dt>
              <dd>{taskPriority[row.priority]}</dd>
            </div>
            <div>
              <dt>Start Date</dt>
              <dd>{row.start ? formatDate(row.start) : "—"}</dd>
            </div>
            <div>
              <dt>Due Date</dt>
              <dd>{row.end ? formatDate(row.end) : "—"}</dd>
            </div>
            {row.estimate !== null && (
              <div>
                <dt>Estimate</dt>
                <dd>{row.estimate}</dd>
              </div>
            )}
            {row.trackedMinutes !== null && (
              <div>
                <dt>Tracked Minutes</dt>
                <dd>{row.trackedMinutes}</dd>
              </div>
            )}
          </dl>
          <button
            type="button"
            className="control"
            disabled={busy}
            aria-label={`Edit Task Details for ${row.title}`}
            onClick={() =>
              edit({
                kind: "Task",
                project: view.projectId,
                initial: row,
                tableRevision: view.revision,
              })
            }
          >
            Edit Task Details
          </button>
        </article>
      ))}
    </section>
  );
}

function TableInsights({
  account,
  view,
  ready,
  sessionError,
}: {
  account: Account;
  view: SavedTable["view"];
  ready: boolean;
  sessionError: (error: unknown) => boolean;
}) {
  const [groupBy, setGroupBy] = useState<AggregateGrouping>();
  const [metric, setMetric] = useState<ChartMetric>("tasks");
  return (
    <div className="view-summary reader-summary">
      <div className="view-summary-controls">
        <label>
          Chart By
          <select
            value={groupBy ?? ""}
            disabled={!ready}
            onChange={(event) => {
              const value = event.target.value;
              setGroupBy(value === "status" || value === "priority" ? value : undefined);
            }}
          >
            <option value="">Off</option>
            <option value="status">Status</option>
            <option value="priority">Priority</option>
          </select>
        </label>
        {groupBy && (
          <label>
            Chart Value
            <select
              value={metric}
              disabled={!ready}
              onChange={(event) => setMetric(event.target.value === "sum" ? "sum" : "tasks")}
            >
              <option value="tasks">Task Count</option>
              <option value="sum">Estimate Sum</option>
            </select>
          </label>
        )}
      </div>
      {groupBy && ready && (
        <TableChart
          key={JSON.stringify([
            account.origin,
            account.owner,
            view.projectId,
            view.id,
            view.revision,
            groupBy,
          ])}
          account={account}
          view={view}
          groupBy={groupBy}
          metric={metric}
          sessionError={sessionError}
        />
      )}
    </div>
  );
}

function TableChart({
  account,
  view,
  groupBy,
  metric,
  sessionError,
}: {
  account: Account;
  view: SavedTable["view"];
  groupBy: AggregateGrouping;
  metric: ChartMetric;
  sessionError: (error: unknown) => boolean;
}) {
  const [snapshot, setSnapshot] = useState<{
    view: SavedTable["view"];
    result: Awaited<ReturnType<typeof readTableAggregates>> | "failed";
  }>();
  useEffect(() => {
    let current = true;
    void readTableAggregates(account, view, groupBy).then(
      (data) => {
        if (current) setSnapshot({ view, result: data });
      },
      (error: unknown) => {
        if (current && !sessionError(error)) setSnapshot({ view, result: "failed" });
      }
    );
    return () => {
      current = false;
    };
  }, [account, view, groupBy, sessionError]);

  const result = snapshot?.view === view ? snapshot.result : undefined;
  if (result === "failed") return <p role="alert">Couldn’t load the chart. Refresh the view.</p>;
  if (!result) return <p role="status">Loading chart…</p>;
  return (
    <AggregateDisplay
      result={result}
      field="estimate"
      title="Estimate"
      groupBy={groupBy}
      metric={metric}
    />
  );
}
