import { createViewRequestSchema, type ViewLayoutDto } from "@milestones/contracts";
import { viewLayouts } from "@web/planning/view-layout";
import { useSearchParams } from "react-router-dom";

export function useLayoutParam(initial: ViewLayoutDto) {
  const [search] = useSearchParams();
  return createViewRequestSchema.shape.layout.safeParse(search.get("layout")).data ?? initial;
}

export function LayoutTabs({
  label,
  layout,
  order,
}: {
  label: string;
  layout: ViewLayoutDto;
  order: ViewLayoutDto[];
}) {
  const [search, setSearch] = useSearchParams();
  return (
    <fieldset className="view-tabs">
      <legend className="sr-only">{label}</legend>
      {order.map((key) => {
        const { label, icon: Icon } = viewLayouts[key];
        return (
          <button
            type="button"
            key={key}
            aria-pressed={layout === key}
            onClick={() => {
              const next = new URLSearchParams(search);
              next.set("layout", key);
              setSearch(next);
            }}
          >
            <Icon size={14} aria-hidden /> {label}
          </button>
        );
      })}
    </fieldset>
  );
}
