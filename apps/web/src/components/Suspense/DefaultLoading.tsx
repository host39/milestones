import "@web/components/Suspense/loading.css";

const MILESTONES = [12, 44, 76, 108];

/** A plan moves along its line and reaches one milestone after the other. */
export function DefaultLoading({ label = "Opening Milestones" }: { label?: string }) {
  return (
    <div role="status" className="app-loading">
      <svg aria-hidden="true" className="app-loading-art" viewBox="0 0 120 80">
        <path className="art-track" d="M12 40H108" />
        <path className="art-draw" pathLength={1} d="M12 40H108" />
        {MILESTONES.map((x, index) => (
          <g key={x} transform={`translate(${x} 40) rotate(45)`}>
            <rect className="art-panel" x={-7} y={-7} width={14} height={14} rx={3} />
            <rect
              className="art-accent art-on"
              x={-8}
              y={-8}
              width={16}
              height={16}
              rx={3}
              style={{ animationDelay: `${index * 0.48}s` }}
            />
          </g>
        ))}
      </svg>
      {label}
    </div>
  );
}
