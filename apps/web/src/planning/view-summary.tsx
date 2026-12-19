import type { FieldDto, NumberStatsDto, ViewAggregatesDto, ViewDto } from "@milestones/contracts";
import { type AggregateField, type AggregateGrouping, getViewAggregates } from "@web/api/planning";
import { readNumberFields, unauthorized } from "@web/planning/data";
import { taskStatus } from "@web/planning/lists";
import { useEffect, useState } from "react";

type Props = {
  view: ViewDto;
  filter?: string;
  ready: boolean;
  expire: () => void;
};

type ChartMetric = "tasks" | "sum";
type SummaryGroup = { label: string; stats: NumberStatsDto };

export function ViewSummary({ view, filter, ready, expire }: Props) {
  const [choice, setChoice] = useState("");
  const [groupBy, setGroupBy] = useState<AggregateGrouping>();
  const [metric, setMetric] = useState<ChartMetric>();
  const [fields, setFields] = useState<FieldDto[] | "failed">();
  const open = choice !== "";
  const projectId = view.projectId;
  useEffect(() => {
    if (!open) return;
    const request = new AbortController();
    const signal = AbortSignal.any([request.signal, AbortSignal.timeout(60000)]);
    void readNumberFields(projectId, signal).then(
      (data) => {
        if (!request.signal.aborted) setFields(data);
      },
      (error: unknown) => {
        if (request.signal.aborted) return;
        if (unauthorized(error)) expire();
        else setFields("failed");
      }
    );
    return () => request.abort();
  }, [open, projectId, expire]);

  const numbers = Array.isArray(fields) ? fields : [];
  const number = numbers.find(({ id }) => choice === `number.${id}`);
  const field: AggregateField | undefined =
    choice === "estimate" ? "estimate" : number && `number.${number.id}`;

  return (
    <div className="view-summary">
      <div className="view-summary-controls">
        <label>
          Summarize
          <select
            value={choice}
            onChange={(event) => {
              const value = event.target.value;
              setChoice(value);
              if (!value) {
                setFields(undefined);
                setGroupBy(undefined);
                setMetric(undefined);
              }
            }}
          >
            <option value="">Off</option>
            <option value="estimate">Estimate</option>
            {(!fields || fields === "failed" || choice === "number") && (
              <option value="number">Number field</option>
            )}
            {numbers.map(({ id, title }) => (
              <option key={id} value={`number.${id}`}>
                {title}
              </option>
            ))}
          </select>
        </label>
        {field && (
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
        {field && groupBy && (
          <label>
            Chart
            <select
              value={metric ?? ""}
              onChange={(event) => {
                const value = event.target.value;
                setMetric(value === "tasks" || value === "sum" ? value : undefined);
              }}
            >
              <option value="">Off</option>
              <option value="tasks">Task Count</option>
              <option value="sum">Sum</option>
            </select>
          </label>
        )}
      </div>
      {choice === "number" && <NumberFieldStatus fields={fields} />}
      {field && ready && (
        <SummaryResults
          key={JSON.stringify([view.revision, field, filter, groupBy])}
          view={view}
          field={field}
          title={number?.title ?? "Estimate"}
          filter={filter}
          groupBy={groupBy}
          metric={metric}
          expire={expire}
        />
      )}
    </div>
  );
}

function NumberFieldStatus({ fields }: { fields?: FieldDto[] | "failed" }) {
  if (!fields) return <p role="status">Loading Number fields…</p>;
  if (fields === "failed") return <p role="alert">Couldn’t load Number fields.</p>;
  if (!fields.length) return <p>No live Number fields.</p>;
  return null;
}

function SummaryResults({
  view,
  field,
  title,
  filter,
  groupBy,
  metric,
  expire,
}: Omit<Props, "ready"> & {
  field: AggregateField;
  title: string;
  groupBy?: AggregateGrouping;
  metric?: ChartMetric;
}) {
  const [result, setResult] = useState<ViewAggregatesDto | "failed">();
  useEffect(() => {
    const request = new AbortController();
    void getViewAggregates(view, { field, filter, groupBy }, request.signal).then(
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
  }, [view, field, filter, groupBy, expire]);

  if (result === "failed") return <p role="alert">Couldn’t load the summary.</p>;
  if (!result) return <p role="status">Loading summary…</p>;
  const groups = result.groups.map((group) => ({
    label: group.kind === "status" ? taskStatus[group.status] : group.priority,
    stats: group.stats,
  }));
  return (
    <>
      {groupBy && metric && (
        <CurrentStateChart groups={groups} groupBy={groupBy} metric={metric} title={title} />
      )}
      <SummaryTable result={result.overall} groups={groups} title={title} field={field} />
    </>
  );
}

function SummaryTable({
  result,
  groups,
  title,
  field,
}: {
  result: NumberStatsDto;
  groups: SummaryGroup[];
  title: string;
  field: AggregateField;
}) {
  return (
    <table aria-label={`${title} summary`}>
      <thead>
        <tr>
          <th scope="col">Scope</th>
          <th scope="col">Tasks</th>
          <th scope="col">{field === "estimate" ? "Estimates" : "Values"}</th>
          <th scope="col">Sum</th>
          <th scope="col">Average</th>
          <th scope="col">Minimum</th>
          <th scope="col">Maximum</th>
        </tr>
      </thead>
      <tbody>
        <SummaryRow label="Overall" stats={result} />
        {groups.map(({ label, stats }) => (
          <SummaryRow key={label} label={label} stats={stats} />
        ))}
      </tbody>
    </table>
  );
}

const numeric = new Intl.NumberFormat(undefined, { maximumFractionDigits: 20 });

function CurrentStateChart({
  groups,
  groupBy,
  metric,
  title,
}: {
  groups: SummaryGroup[];
  groupBy: AggregateGrouping;
  metric: ChartMetric;
  title: string;
}) {
  const rows = groups.map(({ label, stats }) => ({
    label,
    value: metric === "tasks" ? stats.taskCount : stats.valueCount > 0 ? stats.sum : null,
  }));
  if (!rows.length) return <p>No tasks match the current filter.</p>;
  const values = rows.map(({ value }) => value ?? 0);
  const scale = Math.max(1, ...values.map(Math.abs));
  const minimum = Math.min(0, ...values) / scale;
  const maximum = Math.max(0, ...values) / scale;
  const range = maximum - minimum || 1;
  const position = (value: number) => ((value / scale - minimum) / range) * 100;
  const zero = position(0);
  return (
    <ul
      className="view-summary-chart"
      aria-label={`${metric === "tasks" ? "Task count" : `${title} sum`} by ${groupBy}`}
    >
      {rows.map(({ label, value }) => {
        const end = position(value ?? 0);
        return (
          <li key={label}>
            <span className="capitalize">{label}</span>
            <span className="view-summary-track" aria-hidden="true">
              <span style={{ insetInlineStart: `${zero}%` }} />
              <span
                style={{
                  insetInlineStart: `${Math.min(zero, end)}%`,
                  inlineSize: `${Math.abs(end - zero)}%`,
                }}
              />
            </span>
            <span>{value === null ? "—" : numeric.format(value)}</span>
          </li>
        );
      })}
    </ul>
  );
}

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
