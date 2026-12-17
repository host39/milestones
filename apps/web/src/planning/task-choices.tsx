import { type TaskDto, taskSchema } from "@milestones/contracts";
import { taskPriority, taskStatus } from "@web/planning/lists";

export function TaskChoices({
  draft,
  update,
}: {
  draft: Pick<TaskDto, "status" | "priority">;
  update: <Field extends "status" | "priority">(field: Field, value: TaskDto[Field]) => void;
}) {
  return (
    <>
      <label>
        Status
        <select
          value={draft.status}
          onChange={(event) =>
            update("status", taskSchema.shape.status.parse(event.currentTarget.value))
          }
        >
          {Object.entries(taskStatus).map(([value, label]) => (
            <option key={value} value={value}>
              {label}
            </option>
          ))}
        </select>
      </label>
      <label>
        Priority
        <select
          value={draft.priority}
          onChange={(event) =>
            update("priority", taskSchema.shape.priority.parse(event.currentTarget.value))
          }
        >
          {Object.entries(taskPriority).map(([value, label]) => (
            <option key={value} value={value}>
              {label}
            </option>
          ))}
        </select>
      </label>
    </>
  );
}
