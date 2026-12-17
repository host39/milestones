import type { EditTarget, SavedTable } from "@web/android/api";
import { taskPriority, taskStatus } from "@web/planning/lists";
import { sortFields } from "@web/planning/view-sort";
import { StatusPill } from "@web/workspace/controls";
import { formatDate } from "@web/workspace/model";
import { useEffect, useRef } from "react";

export function ProjectTable({
  table,
  busy,
  edit,
}: {
  table: SavedTable;
  busy: boolean;
  edit: (target: EditTarget) => void;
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
