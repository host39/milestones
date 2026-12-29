import {
  type FieldDto,
  type FieldValueDto,
  fieldValueSchema,
  type TaskDto,
} from "@milestones/contracts";
import { fieldOptions, getFieldValue, setFieldValue } from "@web/api/fields";
import { PlanningDataError } from "@web/api/planning";
import { calendar, type FieldEdit, useFieldData } from "@web/planning/field-data";
import { iterationLabel } from "@web/planning/field-iterations";
import { useId, useState } from "react";

async function choices(field: FieldDto, signal: AbortSignal) {
  if (field.type === "singleSelect") return fieldOptions(field, signal);
  if (field.type === "iteration")
    return (await calendar(field, signal)).map((item) => ({
      id: item.id,
      name: iterationLabel(item),
    }));
}

export async function readTaskValue(task: TaskDto, field: FieldDto, signal: AbortSignal) {
  const [{ current, earlierText }, options] = await Promise.all([
    getFieldValue(task, field, signal),
    choices(field, signal),
  ]);
  let earlierChoice = false;
  if (
    earlierText === undefined &&
    current &&
    options &&
    !options.some((option) => option.id === current.value)
  ) {
    if (field.type !== "singleSelect" || current.type !== "singleSelect")
      throw new PlanningDataError();
    const saved = current.value.toLowerCase();
    if (options.some((option) => option.id.toLowerCase() === saved)) throw new PlanningDataError();
    earlierChoice = true;
  }
  return { current, options, earlierText, earlierChoice };
}

export function TaskValue({ task, field, save, failed }: FieldEdit & { task: TaskDto }) {
  const data = useFieldData((signal) => readTaskValue(task, field, signal), failed);
  const [draft, setDraft] = useState<string>();
  return (
    <TaskValueForm
      field={field}
      data={data}
      draft={draft}
      setDraft={setDraft}
      apply={(value) => save((signal) => setFieldValue(task, field, value, signal))}
    />
  );
}

export function TaskValueForm({
  field,
  data,
  draft,
  setDraft,
  apply,
}: {
  field: FieldDto;
  data?: Awaited<ReturnType<typeof readTaskValue>>;
  draft?: string;
  setDraft: (value: string) => void;
  apply: (value: FieldValueDto | null) => void;
}) {
  if (!data) return <p role="status">Loading value…</p>;
  const { options, current, earlierText, earlierChoice } = data;
  if (earlierText !== undefined || earlierChoice)
    return (
      <>
        {earlierText !== undefined ? (
          <>
            <p>
              This text was saved while the field changed to single select. Copy it before clearing
              it.
            </p>
            <label>
              Earlier Text
              <textarea readOnly value={earlierText} rows={4} />
            </label>
          </>
        ) : (
          <p>
            The saved choice is no longer available for this field. You can clear the saved value.
          </p>
        )}
        <div className="form-actions">
          <button type="button" className="control" onClick={() => apply(null)}>
            {earlierChoice ? "Clear Earlier Choice" : "Clear Earlier Text"}
          </button>
        </div>
      </>
    );
  const value = draft ?? String(current?.value ?? "");
  const { type, unit } = field;
  const input = fieldValueSchema.safeParse({
    type,
    value: type === "number" ? Number(value) : value,
  });
  const valid =
    value !== "" &&
    input.success &&
    input.data.value !== current?.value &&
    (!options || options.some((option) => option.id === value));
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        if (valid && input.success) apply(input.data);
      }}
    >
      <ValueControl type={type} options={options} value={value} setDraft={setDraft} />
      {unit && <small>Unit · {unit}</small>}
      {type === "text" && !input.success && <p role="alert">Use up to 4,096 characters.</p>}
      <div className="form-actions">
        {current && (
          <button type="button" className="control" onClick={() => apply(null)}>
            Clear Value
          </button>
        )}
        <button type="submit" className="primary" disabled={!valid}>
          Save Value
        </button>
      </div>
    </form>
  );
}

function ValueControl({
  type,
  options,
  value,
  setDraft,
}: {
  type: FieldDto["type"];
  options?: { id: string; name: string }[];
  value: string;
  setDraft: (value: string) => void;
}) {
  const id = useId();
  return (
    <label htmlFor={id}>
      Value
      {options ? (
        <select
          id={id}
          value={value}
          disabled={!options.length}
          onChange={(event) => setDraft(event.currentTarget.value)}
        >
          <option value="" disabled>
            {options.length ? "Choose a Value" : "No Choices"}
          </option>
          {options.map(({ id, name }) => (
            <option key={id} value={id}>
              {name}
            </option>
          ))}
        </select>
      ) : type === "text" ? (
        <textarea
          id={id}
          value={value}
          rows={4}
          onChange={(event) => setDraft(event.currentTarget.value)}
        />
      ) : (
        <input
          id={id}
          type={type}
          step={type === "number" ? "any" : undefined}
          value={value}
          onChange={(event) => setDraft(event.currentTarget.value)}
        />
      )}
    </label>
  );
}
