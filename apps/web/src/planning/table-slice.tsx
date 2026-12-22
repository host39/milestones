import type { MemberDto } from "@milestones/contracts";
import { InDisplay } from "@web/planning/display-menu";
import { taskPriority, taskStatus } from "@web/planning/lists";
import { isShared, peopleFilters } from "@web/planning/people";
import { useSearchParams } from "react-router-dom";

const fields = {
  status: Object.entries(taskStatus).map(([value, name]) => [value.toLowerCase(), name] as const),
  priority: Object.entries(taskPriority).reverse(),
};

type SliceField = keyof typeof fields | "assignee";

/** A slice is a field, or one clause of the filter language. */
function readSlice(value: string | null): { field?: SliceField; selected?: string } {
  if (value === "assignee") return { field: value };
  if (value === "no:assignee" || /^assignee:(?:"[^"]+"|[^\s",]+)$/.test(value ?? ""))
    return { field: "assignee", selected: value ?? undefined };
  const [field, selected, extra] = value?.split(":") ?? [];
  if ((field !== "status" && field !== "priority") || extra !== undefined) return {};
  const known = fields[field].some(([name]) => name === selected);
  return { field, selected: known ? `${field}:${selected}` : undefined };
}

export function tableSliceFilter(value: string | null) {
  return readSlice(value).selected;
}

export function TableSlice({ disabled, members }: { disabled: boolean; members?: MemberDto[] }) {
  const [search, setSearch] = useSearchParams();
  const { field, selected } = readSlice(search.get("slice"));

  function choose(value: string) {
    const next = new URLSearchParams(search);
    if (value) next.set("slice", value);
    else next.delete("slice");
    setSearch(next, { preventScrollReset: true });
  }

  const values =
    field === "assignee"
      ? peopleFilters(members)
      : field
        ? fields[field].map(([value, name]) => [`${field}:${value}`, name] as const)
        : [];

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
            {(isShared(members) || field === "assignee") && (
              <option value="assignee">Assignee</option>
            )}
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
            {values.map(([value, name]) => (
              <button
                type="button"
                className="control"
                key={value}
                aria-pressed={selected === value}
                onClick={() => choose(value)}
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
