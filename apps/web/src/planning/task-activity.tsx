import type { ActivityDto, TaskDto } from "@milestones/contracts";
import { listRecentActivity } from "@web/api/task-details";
import { SectionStatus, useSection } from "@web/planning/task-section";
import { useCallback } from "react";

const limit = 20;
const when = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

/** Turns a field name such as `trackedMinutes` into "tracked minutes". */
function fieldName(field: string) {
  return field.replace(/[A-Z]/g, (letter) => ` ${letter.toLowerCase()}`);
}

function describe({ action, changedFields }: ActivityDto) {
  if (action !== "updated") return action === "created" ? "Created" : "Deleted";
  return changedFields.length ? `Changed ${changedFields.map(fieldName).join(", ")}` : "Updated";
}

export function TaskActivity({
  task,
  owner,
  expire,
}: {
  task: TaskDto;
  owner: string;
  expire: () => void;
}) {
  const read = useCallback(
    (signal: AbortSignal) => listRecentActivity(task, limit, { owner, signal }),
    [task, owner]
  );
  const { data, retry } = useSection(read, expire);
  if (!data || data === "failed")
    return <SectionStatus data={data} name="activity" retry={retry} />;
  return (
    <ul className="comment-list" aria-label="Task activity">
      {data.map((entry) => (
        <li key={entry.revision}>
          {describe(entry)}
          {entry.source === "taskies" && " from Taskies"}{" "}
          <time dateTime={entry.occurredAt}>{when.format(new Date(entry.occurredAt))}</time>
        </li>
      ))}
    </ul>
  );
}
