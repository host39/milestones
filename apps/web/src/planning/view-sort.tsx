import type { ViewDto } from "@milestones/contracts";

type Sort = ViewDto["sort"];
type Field = Sort[number]["field"];

export const sortFields = {
  title: "Title",
  status: "Status",
  priority: "Priority",
  start: "Start Date",
  due: "Due Date",
} satisfies Record<Field, string>;

const choices = Object.keys(sortFields) as Field[];

export function ViewSortFields({
  value,
  onChange,
  disabled,
}: {
  value: Sort;
  onChange: (sort: Sort) => void;
  disabled: boolean;
}) {
  function fieldChanged(index: number, selected: string) {
    const field = choices.find((choice) => choice === selected);
    if (!field) {
      onChange(value.slice(0, index));
      return;
    }
    const next = [...value];
    next[index] = { field, direction: value[index]?.direction ?? "asc" };
    if (next[0].field === next[1]?.field) next.pop();
    onChange(next);
  }

  function directionChanged(index: number, selected: string) {
    onChange(
      value.map((level, position) =>
        position === index ? { ...level, direction: selected === "desc" ? "desc" : "asc" } : level
      )
    );
  }

  const labels = value.length ? ["Sort By", "Then By"] : ["Sort By"];
  return labels.map((label, index) => {
    const level = value[index];
    return (
      <div className="sort-fields" key={label}>
        <label>
          {label}
          <select
            value={level?.field ?? ""}
            disabled={disabled}
            onChange={(event) => fieldChanged(index, event.currentTarget.value)}
          >
            <option value="">{index ? "None" : "Manual"}</option>
            {choices.map(
              (field) =>
                (!index || field !== value[0].field) && (
                  <option key={field} value={field}>
                    {sortFields[field]}
                  </option>
                )
            )}
          </select>
        </label>
        {level && (
          <label>
            {index ? "Then By Direction" : "Sort Direction"}
            <select
              value={level.direction}
              disabled={disabled}
              onChange={(event) => directionChanged(index, event.currentTarget.value)}
            >
              <option value="asc">Ascending</option>
              <option value="desc">Descending</option>
            </select>
          </label>
        )}
      </div>
    );
  });
}
