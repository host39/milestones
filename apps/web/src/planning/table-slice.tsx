import { InDisplay } from "@web/planning/display-menu";
import { taskPriority, taskStatus } from "@web/planning/lists";
import { useSearchParams } from "react-router-dom";

const fields = {
  status: Object.entries(taskStatus).map(([value, name]) => [value.toLowerCase(), name] as const),
  priority: Object.entries(taskPriority).reverse(),
};

function readSlice(value: string | null): { field?: keyof typeof fields; selected?: string } {
  const [field, selected, extra] = value?.split(":") ?? [];
  if ((field !== "status" && field !== "priority") || extra !== undefined) return {};
  return {
    field,
    selected: fields[field].find(([value]) => value === selected)?.[0],
  };
}

export function tableSliceFilter(value: string | null) {
  const { field, selected } = readSlice(value);
  return field && selected ? `${field}:${selected}` : undefined;
}

export function TableSlice({ disabled }: { disabled: boolean }) {
  const [search, setSearch] = useSearchParams();
  const { field, selected } = readSlice(search.get("slice"));

  function choose(value: string) {
    const next = new URLSearchParams(search);
    if (value) next.set("slice", value);
    else next.delete("slice");
    setSearch(next, { preventScrollReset: true });
  }

  return (
    <>
      <InDisplay>
        <label>
          Slice By
          <select
            value={field ?? ""}
            disabled={disabled}
            onChange={(event) => choose(event.target.value)}
          >
            <option value="">None</option>
            <option value="status">Status</option>
            <option value="priority">Priority</option>
          </select>
        </label>
      </InDisplay>
      {field && (
        <aside className="table-slice" aria-label="Table slices">
          <fieldset className="table-slice-values" disabled={disabled}>
            <legend className="sr-only">Slice values</legend>
            <button
              type="button"
              className="control"
              aria-pressed={!selected}
              onClick={() => choose(field)}
            >
              All
            </button>
            {fields[field].map(([value, name]) => (
              <button
                type="button"
                className="control"
                key={value}
                aria-pressed={selected === value}
                onClick={() => choose(`${field}:${value}`)}
              >
                {name}
              </button>
            ))}
          </fieldset>
        </aside>
      )}
    </>
  );
}
