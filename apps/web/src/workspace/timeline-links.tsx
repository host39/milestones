import type { Task } from "@web/workspace/model";
import { useId } from "react";

export type TimelineTask = Pick<Task, "id" | "title" | "status" | "start" | "due"> & {
  dependencies?: string[];
};

type Position = (date: string) => number;

export function timelinePlacement(task: TimelineTask, position: Position, range: number) {
  const start = position(task.start || task.due);
  if (!task.start || !task.due) {
    const center = start + 0.5 / range;
    return { start: center, end: center, point: true };
  }
  return { start, end: position(task.due) + 1 / range, point: false };
}

export function TimelineLinks({
  rows,
  position,
  range,
}: {
  rows: (TimelineTask | undefined)[];
  position: Position;
  range: number;
}) {
  const marker = useId();
  const placements = new Map(
    rows.flatMap((task, index) =>
      task ? [[task.id, { task, index, ...timelinePlacement(task, position, range) }] as const] : []
    )
  );
  const connectors = [...placements.values()].flatMap(({ task, index, start: anchor }) => {
    const target = anchor * 1000;
    if (target < 0 || target > 1000) return [];
    return (task.dependencies ?? []).flatMap((id) => {
      const source = placements.get(id);
      if (!source) return [];
      const start = source.end * 1000;
      if (start < 0 || start > 1000) return [];
      const y1 = source.index * 40 + 20;
      const y2 = index * 40 + 20;
      const bend = Math.min(995, Math.max(start, target) + 16);
      return [{ id: `${id}:${task.id}`, path: `M ${start} ${y1} H ${bend} V ${y2} H ${target}` }];
    });
  });
  if (!connectors.length) return null;
  return (
    <svg
      className="timeline-links"
      aria-hidden="true"
      width="100%"
      height="100%"
      viewBox={`0 0 1000 ${rows.length * 40}`}
      preserveAspectRatio="none"
    >
      <defs>
        <marker id={marker} markerWidth="7" markerHeight="7" refX="6" refY="3.5" orient="auto">
          <path d="M0 0 L7 3.5 L0 7 Z" fill="currentColor" />
        </marker>
      </defs>
      {connectors.map((edge) => (
        <path
          key={edge.id}
          d={edge.path}
          markerEnd={`url(#${marker})`}
          fill="none"
          stroke="currentColor"
          vectorEffect="non-scaling-stroke"
        />
      ))}
    </svg>
  );
}
