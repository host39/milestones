import { createViewRequestSchema, type ViewLayoutDto } from "@milestones/contracts";
import { Layers, List, SquareKanban } from "lucide-react";

export const viewLayouts = {
  table: { label: "Table", icon: List },
  board: { label: "Board", icon: SquareKanban },
  roadmap: { label: "Roadmap", icon: Layers },
} satisfies Record<ViewLayoutDto, { label: string; icon: typeof List }>;

export function ViewLayoutField({
  value,
  label = "Layout",
  disabled,
  onChange,
}: {
  value?: ViewLayoutDto;
  label?: string;
  disabled?: boolean;
  onChange?: (layout: ViewLayoutDto) => void;
}) {
  return (
    <label>
      {label}
      <select
        name="layout"
        disabled={disabled}
        value={value}
        defaultValue={value === undefined ? "table" : undefined}
        onChange={
          onChange &&
          ((event) => onChange(createViewRequestSchema.shape.layout.parse(event.target.value)))
        }
      >
        {Object.entries(viewLayouts).map(([key, entry]) => (
          <option key={key} value={key}>
            {entry.label}
          </option>
        ))}
      </select>
    </label>
  );
}
