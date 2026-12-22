import {
  type Account,
  readProjectHistory,
  readTableAggregates,
  readTableIterationProgress,
  type SavedTable,
} from "@web/android/api";
import { type SetTaskStatus, TaskCard, type TaskTarget, ViewTitle } from "@web/android/tasks";
import type { AggregateGrouping } from "@web/api/planning";
import { AggregateDisplay, type ChartMetric } from "@web/planning/aggregate-display";
import { IterationInsights } from "@web/planning/iteration-insights";
import { HistoryResults } from "@web/planning/project-history";
import { sortFields } from "@web/planning/view-sort";
import { useCallback, useEffect, useState } from "react";

export function ProjectTable({
  table,
  busy,
  edit,
  setStatus,
}: {
  table: SavedTable;
  busy: boolean;
  edit: (target: TaskTarget) => void;
  setStatus: SetTaskStatus;
}) {
  const { view, items } = table;
  const sort = view.sort.map(
    ({ field, direction }) =>
      `${sortFields[field]} (${direction === "asc" ? "Ascending" : "Descending"})`
  );
  return (
    <section aria-label={view.title}>
      <ViewTitle title={view.title} />
      <dl className="view-rules">
        <div>
          <dt>Filter</dt>
          <dd className="filter-chip">{view.filter || "All Tasks"}</dd>
        </div>
        <div>
          <dt>Sort</dt>
          <dd className="filter-chip">{sort.length ? sort.join(", ") : "Manual"}</dd>
        </div>
      </dl>
      {items.length === 0 && <p className="empty">No tasks match this view</p>}
      <div className="task-list">
        {items.map((task) => (
          <TaskCard
            key={task.id}
            target={{
              kind: "Task",
              project: view.projectId,
              initial: task,
              tableRevision: view.revision,
            }}
            task={task}
            busy={busy}
            edit={edit}
            setStatus={setStatus}
          />
        ))}
      </div>
    </section>
  );
}

export function TableInsights({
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
  const props = { account, ready, sessionError };
  return (
    <section aria-label="Insights">
      <TableChartControls {...props} view={view} />
      <ReaderIterations {...props} view={view} />
      <TableHistory {...props} project={view.projectId} />
    </section>
  );
}

type HistoryProps = {
  account: Account;
  project: string;
  sessionError: (error: unknown) => boolean;
};

function TableHistory({ ready, ...props }: HistoryProps & { ready: boolean }) {
  const [open, setOpen] = useState(false);
  return (
    <details
      className="view-summary progress-history reader-summary"
      onToggle={(event) => setOpen(event.currentTarget.open)}
    >
      <summary>Project Progress History</summary>
      {open && ready && <HistoryRead {...props} />}
    </details>
  );
}

function HistoryRead({ account, project, sessionError }: HistoryProps) {
  const [samples, setSamples] = useState<
    Awaited<ReturnType<typeof readProjectHistory>> | "failed"
  >();
  useEffect(() => {
    const request = new AbortController();
    void readProjectHistory(account, project).then(
      (data) => {
        if (!request.signal.aborted) setSamples(data);
      },
      (error: unknown) => {
        if (!request.signal.aborted && !sessionError(error)) setSamples("failed");
      }
    );
    return () => request.abort();
  }, [account, project, sessionError]);

  if (samples === "failed") return <p role="alert">Couldn’t load progress history.</p>;
  if (!samples) return <p role="status">Loading progress history…</p>;
  if (!samples.length) return <p>No project observations have been recorded yet.</p>;
  return <HistoryResults samples={samples} downloads={false} />;
}

function ReaderIterations({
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
  const load = useCallback(
    (offset: number) => readTableIterationProgress(account, view, offset),
    [account, view]
  );
  return (
    <IterationInsights
      key={JSON.stringify([account.origin, account.owner, view.id, view.revision])}
      ready={ready}
      load={load}
      handleError={sessionError}
    />
  );
}

function TableChartControls({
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
