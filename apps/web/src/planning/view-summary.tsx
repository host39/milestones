import type { FieldDto, NumberStatsDto, ViewAggregatesDto, ViewDto } from "@milestones/contracts";
import { type AggregateField, type AggregateGrouping, getViewAggregates } from "@web/api/planning";
import { AggregateDisplay, type ChartMetric } from "@web/planning/aggregate-display";
import { readNumberFields, unauthorized } from "@web/planning/data";
import { type ReactNode, useEffect, useMemo, useState } from "react";

type Props = {
  view: ViewDto;
  filter?: string;
  rowGrouping?: AggregateGrouping;
  ready: boolean;
  expire: () => void;
  children: (summary?: TableSummary) => ReactNode;
};

export type TableSummary = {
  title: string;
  unit?: string | null;
  overall: NumberStatsDto;
  groups: ReadonlyMap<string, NumberStatsDto>;
};

const groupOptions = [
  ["rows", "Table Rows"],
  ["none", "None"],
  ["status", "Status"],
  ["priority", "Priority"],
] as const;

function tableSummary(
  result: ViewAggregatesDto | "failed" | undefined,
  title: string,
  unit: string | null | undefined,
  showGroups: boolean
): TableSummary | undefined {
  if (!result || result === "failed") return undefined;
  const groups = showGroups ? result.groups : [];
  return {
    title,
    unit,
    overall: result.overall,
    groups: new Map(
      groups.map((bucket) => [
        bucket.kind === "status" ? bucket.status : bucket.priority,
        bucket.stats,
      ])
    ),
  };
}

export function ViewSummary({ view, filter, rowGrouping, ready, expire, children }: Props) {
  const [choice, setChoice] = useState("");
  const [group, setGroup] = useState<(typeof groupOptions)[number][0]>("rows");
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

  const groupBy = group === "rows" ? rowGrouping : group === "none" ? undefined : group;
  const title = number?.title ?? "Estimate";
  const result = useSummaryResults(view, ready ? field : undefined, filter, groupBy, expire);
  const summary = tableSummary(result, title, number?.unit, groupBy === rowGrouping);

  return (
    <>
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
                  setGroup("rows");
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
                value={group}
                onChange={(event) => setGroup(groupOptions[event.currentTarget.selectedIndex][0])}
              >
                {groupOptions.map(([value, name]) => (
                  <option value={value} key={value}>
                    {name}
                  </option>
                ))}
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
            result={result}
            field={field}
            title={title}
            groupBy={groupBy}
            metric={metric}
          />
        )}
      </div>
      {children(summary)}
    </>
  );
}

function NumberFieldStatus({ fields }: { fields?: FieldDto[] | "failed" }) {
  if (!fields) return <p role="status">Loading Number fields…</p>;
  if (fields === "failed") return <p role="alert">Couldn’t load Number fields.</p>;
  if (!fields.length) return <p>No live Number fields.</p>;
  return null;
}

function useSummaryResults(
  view: ViewDto,
  field: AggregateField | undefined,
  filter: string | undefined,
  groupBy: AggregateGrouping | undefined,
  expire: () => void
) {
  const query = useMemo(
    () => field && { view, field, filter, groupBy },
    [view, field, filter, groupBy]
  );
  const [result, setResult] = useState<{
    query: typeof query;
    data: ViewAggregatesDto | "failed";
  }>();
  useEffect(() => {
    if (!query) return;
    const request = new AbortController();
    void getViewAggregates(query.view, query, request.signal).then(
      (data) => {
        if (!request.signal.aborted) setResult({ query, data });
      },
      (error: unknown) => {
        if (request.signal.aborted) return;
        if (unauthorized(error)) expire();
        else setResult({ query, data: "failed" });
      }
    );
    return () => request.abort();
  }, [query, expire]);
  return result?.query === query ? result?.data : undefined;
}

function SummaryResults({
  result,
  field,
  title,
  groupBy,
  metric,
}: {
  result?: ViewAggregatesDto | "failed";
  field: AggregateField;
  title: string;
  groupBy?: AggregateGrouping;
  metric?: ChartMetric;
}) {
  if (result === "failed") return <p role="alert">Couldn’t load the summary.</p>;
  if (!result) return <p role="status">Loading summary…</p>;
  return (
    <AggregateDisplay
      result={result}
      field={field}
      title={title}
      groupBy={groupBy}
      metric={metric}
    />
  );
}
