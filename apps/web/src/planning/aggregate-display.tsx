import type { NumberStatsDto, ViewAggregatesDto } from "@milestones/contracts";
import type { AggregateField, AggregateGrouping } from "@web/api/planning";
import { taskStatus } from "@web/planning/lists";

export type ChartMetric = "tasks" | "sum";
type SummaryGroup = { label: string; stats: NumberStatsDto };

export function AggregateDisplay({
  result,
  field,
  title,
  groupBy,
  metric,
}: {
  result: ViewAggregatesDto;
  field: AggregateField;
  title: string;
  groupBy?: AggregateGrouping;
  metric?: ChartMetric;
}) {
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

export function formatSummaryNumber(value: number) {
  return numeric.format(value);
}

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
            <span>{value === null ? "—" : formatSummaryNumber(value)}</span>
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
        <td key={key}>{value === null ? "—" : formatSummaryNumber(value)}</td>
      ))}
    </tr>
  );
}
