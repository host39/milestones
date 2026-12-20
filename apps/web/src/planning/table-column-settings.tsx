import type { FieldDto } from "@milestones/contracts";
import { tableColumns } from "@web/planning/table-column-widths";
import { ArrowDown, ArrowUp } from "lucide-react";

export function TableColumnSettings({
  fields,
  selected,
  toggle,
  order,
  change,
  disabled,
}: {
  fields?: FieldDto[] | "failed";
  selected: string[];
  toggle: (id: string) => void;
  order: string[];
  change: (order: string[]) => void;
  disabled: boolean;
}) {
  return (
    <fieldset className="view-field-settings" disabled={disabled}>
      <legend>Visible Fields</legend>
      {Array.isArray(fields) ? (
        <ColumnChoices
          fields={fields}
          selected={selected}
          toggle={toggle}
          order={order}
          change={change}
        />
      ) : (
        <p aria-live="polite">
          {fields === "failed" ? "Couldn’t load project fields." : "Loading fields…"}
        </p>
      )}
    </fieldset>
  );
}

function ColumnChoices({
  fields,
  selected,
  toggle,
  order,
  change,
}: {
  fields: FieldDto[];
  selected: string[];
  toggle: (id: string) => void;
  order: string[];
  change: (order: string[]) => void;
}) {
  const visible = tableColumns(
    fields.filter(({ id }) => selected.includes(id)),
    order
  );
  const keys = visible.map(({ id }) => id);
  const shown = new Set(keys);
  const hidden = tableColumns(fields).filter(({ id }) => !shown.has(id));
  const custom = new Set(fields.map(({ id }) => id));
  const retained = order.filter((id) => !shown.has(id) && custom.has(id));

  function move(index: number, direction: -1 | 1) {
    const next = [...keys];
    const destination = index + direction;
    [next[index], next[destination]] = [next[destination], next[index]];
    change([...next, ...retained]);
  }

  function toggleColumn(id: string) {
    if (custom.has(id)) return toggle(id);
    const next = shown.has(id) ? keys.filter((key) => key !== id) : [...keys, id];
    change([...next, ...retained]);
  }

  return (
    <>
      <div className="view-field-choices">
        {[...visible, ...hidden].map(({ id, title }, index) => (
          <div className="table-column-choice" key={id}>
            <label>
              <input
                type="checkbox"
                checked={shown.has(id)}
                disabled={id === "title"}
                onChange={() => toggleColumn(id)}
              />
              {title}
            </label>
            {index < keys.length && (
              <>
                <button
                  type="button"
                  className="icon-button"
                  aria-label={`Move ${title} earlier`}
                  disabled={index === 0}
                  onClick={() => move(index, -1)}
                >
                  <ArrowUp size={15} aria-hidden />
                </button>
                <button
                  type="button"
                  className="icon-button"
                  aria-label={`Move ${title} later`}
                  disabled={index === keys.length - 1}
                  onClick={() => move(index, 1)}
                >
                  <ArrowDown size={15} aria-hidden />
                </button>
              </>
            )}
          </div>
        ))}
      </div>
      {order.length > 0 && (
        <button type="button" className="control" onClick={() => change([])}>
          Reset Order and Built-ins
        </button>
      )}
    </>
  );
}
