import type { TimelineTask } from "@web/workspace/timeline-links";
import { type ReactNode, useState } from "react";

const dateFormat = new Intl.DateTimeFormat("en-GB", { dateStyle: "medium", timeZone: "UTC" });

function dateCell(date: string) {
  return date ? <time dateTime={date}>{dateFormat.format(new Date(date))}</time> : "No date";
}

export function RoadmapSchedule<T extends TimelineTask>({
  tasks,
  itemLabel,
  label,
  predecessors,
  dates,
  disabled,
}: {
  tasks: T[];
  itemLabel: string;
  label?: (task: T) => ReactNode;
  predecessors: (task: T) => string[];
  dates?: (task: T) => void;
  disabled?: boolean;
}) {
  const [expanded, setExpanded] = useState(false);
  if (!tasks.length) return null;
  return (
    <details
      className="roadmap-schedule"
      onToggle={(event) => setExpanded(event.currentTarget.open)}
    >
      <summary>Schedule Table</summary>
      {expanded && (
        <div className="roadmap-schedule-scroll">
          <table>
            <caption className="sr-only">Roadmap Schedule</caption>
            <thead>
              <tr>
                <th scope="col">{itemLabel}</th>
                <th scope="col">Start</th>
                <th scope="col">Due</th>
                <th scope="col">Status</th>
                <th scope="col">Predecessors</th>
                {dates && <th scope="col">Dates</th>}
              </tr>
            </thead>
            <tbody>
              {tasks.map((task) => (
                <tr key={task.id}>
                  <th scope="row">{label ? label(task) : task.title}</th>
                  <td>{dateCell(task.start)}</td>
                  <td>{dateCell(task.due)}</td>
                  <td>{task.status}</td>
                  <td>{predecessors(task).join(", ") || "None"}</td>
                  {dates && (
                    <td>
                      <button
                        type="button"
                        className="control"
                        aria-label={`Edit dates for ${task.title}`}
                        disabled={disabled}
                        onClick={() => dates(task)}
                      >
                        Edit Dates
                      </button>
                    </td>
                  )}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </details>
  );
}
