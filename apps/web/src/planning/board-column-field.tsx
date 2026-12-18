import type { FieldDto } from "@milestones/contracts";

type Props = {
  fields?: FieldDto[];
  value: string | null;
  change: (value: string | null) => void;
  disabled: boolean;
};

export function BoardColumnField({ fields, value, change, disabled }: Props) {
  const choices = fields?.filter(({ type }) => type === "singleSelect" || type === "iteration");
  return (
    <label>
      Column Source
      <select
        value={value ?? ""}
        disabled={disabled || !choices}
        onChange={(event) => change(event.currentTarget.value || null)}
      >
        <option value="">Status</option>
        {value && !choices?.some((choice) => choice.id === value) && (
          <option value={value} disabled>
            Current column field
          </option>
        )}
        {choices?.map(({ id, title }) => (
          <option key={id} value={id}>
            {title}
          </option>
        ))}
      </select>
    </label>
  );
}
