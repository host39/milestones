import type { FieldDto, ViewAggregatesDto, ViewDto } from "@milestones/contracts";
import { type AggregateField, type AggregateGrouping, getViewAggregates } from "@web/api/planning";
import { AggregateDisplay, type ChartMetric } from "@web/planning/aggregate-display";
import { readNumberFields, unauthorized } from "@web/planning/data";
import { useEffect, useState } from "react";

type Props = {
  view: ViewDto;
  filter?: string;
  ready: boolean;
  expire: () => void;
};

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
