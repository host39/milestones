import type { LabelDto, TaskDto } from "@milestones/contracts";
import {
  assignLabel,
  createLabel,
  listAvailableLabels,
  listTaskLabels,
  unassignLabel,
} from "@web/api/task-details";
import { collect } from "@web/planning/data";
import { colorValue } from "@web/planning/directory";
import { SectionStatus, useSection } from "@web/planning/task-section";
import { X } from "lucide-react";
import { type CSSProperties, type FormEvent, useCallback } from "react";

const newLabelColor: LabelDto["color"] = [100, 116, 139];

export function TaskLabels({
  task,
  owner,
  locked,
  changed,
  expire,
}: {
  task: TaskDto;
  owner: string;
  locked: boolean;
  changed: () => void;
  expire: () => void;
}) {
  const read = useCallback(
    async (signal: AbortSignal) => {
      const [labels, assigned] = await Promise.all([
        collect((page, signal) => listAvailableLabels(task, page, { owner, signal }), signal),
        collect((page, signal) => listTaskLabels(task, page, { owner, signal }), signal),
      ]);
      return { labels, assigned };
    },
    [task, owner]
  );
  const { data, busy, error, change, retry } = useSection(read, expire);
  if (!data || data === "failed") return <SectionStatus data={data} name="labels" retry={retry} />;
  const disabled = busy || locked;
  const byId = new Map(data.labels.map((label) => [label.id, label]));
  const used = new Set(data.assigned.map(({ labelId }) => labelId));

  async function save(operation: (signal: AbortSignal) => Promise<unknown>) {
    const saved = await change(operation);
    if (saved) changed();
    return saved;
  }

  async function create(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const form = event.currentTarget;
    const name = String(new FormData(form).get("label")).trim();
    if (!name) return;
    const existing = data !== "failed" && data?.labels.find((label) => label.name === name);
    const saved = await save(async (signal) => {
      const request = { owner, signal };
      const label = existing || (await createLabel(task.projectId, name, newLabelColor, request));
      await assignLabel(task, label.id, request);
    });
    if (saved) form.reset();
  }

  return (
    <>
      {data.assigned.length ? (
        <ul className="label-row" aria-label="Task labels">
          {data.assigned.map((assignment) => {
            const label = byId.get(assignment.labelId);
            const name = label?.name ?? "Unavailable label";
            return (
              <li
                key={assignment.id}
                className="tag project-mark"
                style={{ "--project-color": colorValue(label?.color) } as CSSProperties}
              >
                {name}
                <button
                  type="button"
                  aria-label={`Remove ${name}`}
                  disabled={disabled}
                  onClick={() =>
                    void save((signal) => unassignLabel(task, assignment, { owner, signal }))
                  }
                >
                  <X size={12} aria-hidden />
                </button>
              </li>
            );
          })}
        </ul>
      ) : (
        <p>No labels</p>
      )}
      {data.labels.length > used.size && (
        <label>
          Add Label
          <select
            value=""
            disabled={disabled}
            onChange={(event) => {
              const id = event.currentTarget.value;
              void save((signal) => assignLabel(task, id, { owner, signal }));
            }}
          >
            <option value="">Choose a Label</option>
            {data.labels
              .filter(({ id }) => !used.has(id))
              .map(({ id, name }) => (
                <option key={id} value={id}>
                  {name}
                </option>
              ))}
          </select>
        </label>
      )}
      <form className="inline-form" onSubmit={(event) => void create(event)}>
        <input
          name="label"
          aria-label="New label"
          placeholder="New label"
          maxLength={100}
          required
          disabled={disabled}
        />
        <button type="submit" className="control" disabled={disabled}>
          Create Label
        </button>
      </form>
      {error && <p role="alert">{error}</p>}
    </>
  );
}
