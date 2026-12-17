import {
  createFieldRequestSchema,
  type FieldDto,
  type FieldOptionInput,
  fieldSchema,
  type ProjectDto,
  patchFieldRequestSchema,
  replaceFieldOptionsSchema,
} from "@milestones/contracts";
import { createField, fieldOptions, patchField } from "@web/api/fields";
import type { SaveField } from "@web/planning/custom-fields";
import { type FieldEdit, useFieldData } from "@web/planning/field-data";
import { useState } from "react";

const labels = {
  text: "Text",
  number: "Number",
  date: "Date",
  singleSelect: "Single Select",
  iteration: "Iteration",
} satisfies Record<FieldDto["type"], string>;

function fieldUnit(type: FieldDto["type"], unit: string) {
  return type === "number" ? unit.trim() || null : null;
}

export function FieldDefinition({
  field,
  project,
  save,
}: {
  project: ProjectDto;
  field?: FieldDto;
  save: SaveField;
}) {
  const [title, setTitle] = useState(field?.title ?? "");
  const [type, setType] = useState(field?.type ?? "text");
  const [unit, setUnit] = useState(field?.unit ?? "");
  const [order, setOrder] = useState(String(field?.order ?? ""));
  const name = title.trim();
  const suffix = fieldUnit(type, unit);
  const position = order === "" ? undefined : Number(order);
  const create = createFieldRequestSchema.safeParse({
    title: name,
    type,
    unit: suffix ?? undefined,
    order: position,
  });
  const patch = patchFieldRequestSchema.safeParse({
    ...(field?.title !== name && { title: name }),
    ...(field?.unit !== suffix && { unit: suffix }),
    ...(field?.order !== position && { order: position }),
  });
  const valid = field ? patch.success && position !== undefined : create.success;
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        if (!valid) return;
        if (field && patch.success)
          save(async (signal) => {
            await patchField(field, patch.data, signal);
          });
        else if (create.success)
          save(async (signal) => ({
            fieldId: (await createField(project, create.data, signal)).id,
          }));
      }}
    >
      <label>
        Field Name
        <input required value={title} onChange={(event) => setTitle(event.currentTarget.value)} />
      </label>
      <label>
        Field Type
        <select
          value={type}
          disabled={!!field}
          onChange={(event) => setType(fieldSchema.shape.type.parse(event.currentTarget.value))}
        >
          {Object.entries(labels).map(([value, label]) => (
            <option key={value} value={value}>
              {label}
            </option>
          ))}
        </select>
      </label>
      {type === "number" && (
        <label>
          Unit
          <input value={unit} onChange={(event) => setUnit(event.currentTarget.value)} />
        </label>
      )}
      <label>
        Order
        <input
          type="number"
          min={0}
          max={4294967295}
          required={!!field}
          placeholder="Last"
          value={order}
          onChange={(event) => setOrder(event.currentTarget.value)}
        />
      </label>
      {title && !create.success && (
        <p role="alert">
          Use a name up to 160 characters, a unit up to 16 and a whole number for order.
        </p>
      )}
      <div className="form-actions">
        <button type="submit" className="primary" disabled={!valid}>
          {field ? "Save Field" : "Create Field"}
        </button>
      </div>
    </form>
  );
}

function hex(color: FieldOptionInput["color"]) {
  return `#${color.map((channel) => channel.toString(16).padStart(2, "0")).join("")}`;
}

function color(value: string): FieldOptionInput["color"] {
  return [
    parseInt(value.slice(1, 3), 16),
    parseInt(value.slice(3, 5), 16),
    parseInt(value.slice(5), 16),
  ];
}

export function Options({ field, save, failed }: FieldEdit) {
  const original = useFieldData((signal) => fieldOptions(field, signal), failed);
  const [draft, setDraft] = useState<FieldOptionInput[]>();
  const [selected, setSelected] = useState(0);
  if (!original) return <p role="status">Loading options…</p>;
  const options = draft ?? original;
  const option = options[selected];
  const input = replaceFieldOptionsSchema.safeParse({
    options: options.map((item) => ({ ...item, name: item.name.trim() })),
  });

  function update(patch: Partial<FieldOptionInput>) {
    setDraft(options.map((item, index) => (index === selected ? { ...item, ...patch } : item)));
  }
  function move(to: number) {
    const next = options.slice();
    next.splice(selected, 1);
    next.splice(to, 0, option);
    setDraft(next);
    setSelected(to);
  }

  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        if (draft && input.success)
          save(async (signal) => {
            await fieldOptions(field, signal, input.data);
          });
      }}
    >
      {option && (
        <>
          <label>
            Option
            <select
              value={selected}
              onChange={(event) => setSelected(Number(event.currentTarget.value))}
            >
              {options.map((item, index) => (
                <option key={item.id ?? index} value={index}>
                  {item.name || "New Option"}
                </option>
              ))}
            </select>
          </label>
          <label>
            Option Name
            <input
              required
              value={option.name}
              onChange={(event) => update({ name: event.currentTarget.value })}
            />
          </label>
          <label>
            Color
            <input
              type="color"
              value={hex(option.color)}
              onChange={(event) => update({ color: color(event.currentTarget.value) })}
            />
          </label>
          <label>
            Description
            <textarea
              value={option.description}
              onChange={(event) => update({ description: event.currentTarget.value })}
            />
          </label>
          <div className="field-tabs">
            <button
              type="button"
              className="control"
              disabled={!selected}
              onClick={() => move(selected - 1)}
            >
              Move Up
            </button>
            <button
              type="button"
              className="control"
              disabled={selected === options.length - 1}
              onClick={() => move(selected + 1)}
            >
              Move Down
            </button>
            <button
              type="button"
              className="control"
              onClick={() => {
                setDraft(options.filter((_, index) => index !== selected));
                setSelected(Math.max(0, selected - 1));
              }}
            >
              Remove
            </button>
          </div>
        </>
      )}
      {option?.name && !input.success && (
        <p role="alert">Use unique names up to 64 characters and descriptions up to 256.</p>
      )}
      <div className="form-actions">
        <button
          className="control"
          type="button"
          disabled={options.length >= 32 || !input.success}
          onClick={() => {
            setDraft([...options, { name: "", color: [67, 56, 202], description: "" }]);
            setSelected(options.length);
          }}
        >
          Add Option
        </button>
        <button type="submit" className="primary" disabled={!draft || !input.success}>
          Save Options
        </button>
      </div>
    </form>
  );
}
