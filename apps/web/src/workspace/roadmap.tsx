import type { ProjectDto } from "@milestones/contracts";
import { iosApp } from "@web/ios/app";
import { formatDate, statuses, today } from "@web/workspace/model";
import { type DragHandlers, type DragPosition, usePointerDrag } from "@web/workspace/pointer-drag";
import { downloadRoadmapImage } from "@web/workspace/roadmap-image";
import { RoadmapSchedule } from "@web/workspace/roadmap-schedule";
import { useRoadmapTouch } from "@web/workspace/roadmap-touch";
import { TimelineLinks, type TimelineTask, timelinePlacement } from "@web/workspace/timeline-links";
import { ArrowDownRight, ChevronLeft, ChevronRight, Download, Printer } from "lucide-react";
import {
  type KeyboardEvent,
  type ReactNode,
  type RefObject,
  useEffectEvent,
  useLayoutEffect,
  useRef,
  useState,
} from "react";

const scales = { Day: 1, Week: 7, Month: 31, Quarter: 92, Year: 365 };
const scaleNames = Object.keys(scales) as (keyof typeof scales)[];
const rowCaptions = { Project: "Project", Task: "Project and Task" };
const dayMs = 86_400_000;

function time(date: string) {
  return Date.parse(`${date}T00:00:00Z`);
}

function dateAt(value: number) {
  return new Date(value).toISOString().slice(0, 10);
}

type Edge = "move" | "start" | "due";
type DragItem<T> = { task: T; edge: Edge | "schedule"; width: number };

function shift<T extends TimelineTask>(task: T, edge: Edge, days: number): T {
  if (!days) return task;
  const move = (date: string) => (date ? dateAt(time(date) + days * dayMs) : "");
  if (edge === "start") {
    const start = move(task.start || task.due);
    return { ...task, start: task.due && start > task.due ? task.due : start };
  }
  if (edge === "due") {
    const due = move(task.due || task.start);
    return { ...task, due: task.start && due < task.start ? task.start : due };
  }
  return { ...task, start: move(task.start), due: move(task.due) };
}

function dateDescription({ start, due }: TimelineTask) {
  if (!start) return `due ${formatDate(due)}`;
  if (!due) return `starts ${formatDate(start)}`;
  return `${formatDate(start)} to ${formatDate(due)}`;
}

function dateConflict(task: TimelineTask, tasks: ReadonlyMap<string, TimelineTask>) {
  const start = task.start;
  return Boolean(
    start &&
      task.dependencies?.some((id) => {
        const due = tasks.get(id)?.due;
        return due && due > start;
      })
  );
}

type ProjectDates = Pick<ProjectDto, "title" | "start" | "end">;

function summaryDates(project: ProjectDates, tasks: TimelineTask[]) {
  let first: string | undefined;
  let last: string | undefined;
  for (const task of tasks) {
    const start = task.start || task.due;
    const end = task.due || task.start;
    if (!first || start < first) first = start;
    if (!last || end > last) last = end;
  }
  const start = project.start ?? first ?? project.end;
  const end = project.end ?? last ?? project.start;
  if (!start || !end) return;
  if (end >= start) return { start, end };
  const point = project.start ?? end;
  return { start: point, end: point };
}

function barStyle(start: number, end: number) {
  return {
    left: `${Math.min(0.99, Math.max(0, start)) * 100}%`,
    width: `${Math.max(1, (Math.min(1, end) - Math.max(0, start)) * 100)}%`,
  };
}

function ProjectSummary({
  project,
  tasks,
  position,
  range,
  todayPosition,
}: {
  project: ProjectDates;
  tasks: TimelineTask[];
  position: (date: string) => number;
  range: number;
  todayPosition: number;
}) {
  const summary = summaryDates(project, tasks);
  if (!summary) return null;
  const summaryStart = position(summary.start);
  const summaryEnd = position(summary.end) + 1 / range;
  const projectEnd = project.end ? position(project.end) + 0.5 / range : -1;
  const showToday = todayPosition >= 0 && todayPosition < 1;
  const schedule = `${formatDate(summary.start)} to ${formatDate(summary.end)}`;
  return (
    <div className="timeline-row timeline-project">
      <strong>{project.title}</strong>
      <div className="timeline-project-track">
        {showToday && <span className="today-line" style={{ left: `${todayPosition * 100}%` }} />}
        {summaryEnd > 0 && summaryStart < 1 && (
          <span
            className="timeline-project-bar"
            role="img"
            aria-label={`Project schedule, ${schedule}`}
            title={schedule}
            style={barStyle(summaryStart, summaryEnd)}
          />
        )}
        {project.end && projectEnd >= 0 && projectEnd < 1 && (
          <span
            className="timeline-project-end"
            role="img"
            aria-label={`Project end, ${formatDate(project.end)}`}
            title={`Project end: ${formatDate(project.end)}`}
            style={{ left: `${projectEnd * 100}%` }}
          />
        )}
      </div>
    </div>
  );
}

type RoadmapGrouping<T> = {
  field: string;
  labels: readonly string[];
  /** A task has a row in every group named here. */
  of: (task: T) => readonly string[];
};

function timelineRows<T extends TimelineTask>(
  tasks: T[],
  grouping?: RoadmapGrouping<T>
): Array<
  { key: string; task: T; heading?: never } | { key?: never; heading: string; task?: never }
> {
  if (!grouping) return tasks.map((task) => ({ key: task.id, task }));
  const groups = new Map<string, T[]>();
  for (const task of tasks) {
    for (const label of grouping.of(task)) {
      const group = groups.get(label);
      if (group) group.push(task);
      else groups.set(label, [task]);
    }
  }
  return grouping.labels.flatMap((heading) => {
    const items = groups.get(heading);
    return items
      ? [{ heading }, ...items.map((task) => ({ key: `${heading}:${task.id}`, task }))]
      : [];
  });
}

function RoadmapExport({
  title,
  timeline,
}: {
  title?: string;
  timeline: RefObject<HTMLDivElement | null>;
}) {
  const [failed, setFailed] = useState(false);
  if (!title) return null;
  function download() {
    if (!title || !timeline.current) return;
    setFailed(false);
    void downloadRoadmapImage(timeline.current, title).catch(() => setFailed(true));
  }
  return (
    <>
      <button type="button" className="control" onClick={download}>
        <Download size={14} aria-hidden /> Download PNG
      </button>
      {/* A web view on iOS cannot print. */}
      {!iosApp && (
        <button type="button" className="control" onClick={() => window.print()}>
          <Printer size={14} aria-hidden /> Print / Save as PDF
        </button>
      )}
      {failed && <span role="alert">Couldn’t download the Roadmap image.</span>}
    </>
  );
}

function RoadmapGroupPicker({
  fields,
  value,
  onChange,
}: {
  fields?: { field: string }[];
  value: string;
  onChange: (field: string) => void;
}) {
  if (!fields?.length) return null;
  return (
    <label className="timeline-group-by">
      Group Roadmap By
      <select className="control" value={value} onChange={(event) => onChange(event.target.value)}>
        <option value="">None</option>
        {fields.map(({ field }) => (
          <option key={field}>{field}</option>
        ))}
      </select>
    </label>
  );
}

type Props<T> = {
  project?: ProjectDates;
  disabled?: boolean;
  busy?: boolean;
  printTitle?: string;
  itemLabel?: "Task" | "Project";
  tasks: T[];
  allTasks: T[];
  edit?: (task: T) => void;
  open?: (task: T) => void;
  dates?: (task: T) => void;
  label?: (task: T) => ReactNode;
  rowAction?: (task: T) => ReactNode;
  predecessorTarget?: string;
  scheduleAction?: ReactNode;
  grouping?: RoadmapGrouping<T>[];
};

export function Roadmap<T extends TimelineTask>({
  project,
  tasks,
  allTasks,
  edit,
  open,
  dates,
  label,
  rowAction,
  predecessorTarget,
  scheduleAction,
  grouping,
  disabled,
  busy,
  printTitle,
  itemLabel = "Task",
}: Props<T>) {
  const [scale, setScale] = useState<keyof typeof scales>("Week");
  const [offset, setOffset] = useState(0);
  const [groupBy, setGroupBy] = useState("");
  const [preview, setPreview] = useState<T>();
  const [ghost, setGhost] = useState<{ title: string; point: DragPosition }>();
  const roadmap = useRef<HTMLDivElement>(null);
  const scroll = useRef<HTMLDivElement>(null);
  const datesHeader = useRef<HTMLDivElement>(null);
  const timeline = useRef<HTMLDivElement>(null);
  const controls = { disabled, "aria-disabled": busy || disabled };
  const range = scales[scale] * 6;
  const origin = time(today) + (offset - 2) * scales[scale] * dayMs;
  const position = (date: string) => (time(date) - origin) / (range * dayMs);
  const dated = tasks
    .filter((task) => task.start || task.due)
    .map((task) => (preview?.id === task.id ? preview : task));
  const rows = timelineRows(
    dated,
    grouping?.find(({ field }) => field === groupBy)
  );
  const undated = tasks.filter((task) => !task.start && !task.due);
  const todayPosition = position(today);
  const showToday = todayPosition >= 0 && todayPosition < 1;
  const lookup = new Map(allTasks.map((task) => [task.id, task]));
  if (preview) lookup.set(preview.id, preview);
  const conflicts = dated.filter((task) => dateConflict(task, lookup)).length;

  function changed(item: DragItem<T>, point: DragPosition) {
    if (item.edge !== "schedule") {
      const days = Math.round((point.dx / item.width) * range);
      return shift(item.task, item.edge, days);
    }
    const viewport = scroll.current?.getBoundingClientRect();
    const header = datesHeader.current?.getBoundingClientRect();
    if (
      !viewport ||
      !header ||
      point.y < viewport.top ||
      point.y > viewport.bottom ||
      point.x < Math.max(viewport.left, header.left) ||
      point.x > Math.min(viewport.right, header.right)
    )
      return;
    const day = Math.min(range - 1, Math.floor(((point.x - header.left) / header.width) * range));
    return { ...item.task, due: dateAt(origin + day * dayMs) };
  }

  const { handlers: drag, cancel } = usePointerDrag<DragItem<T>>({
    preview(item, point) {
      setPreview(changed(item, point));
      if (item.edge === "schedule") setGhost({ title: item.task.title, point });
    },
    drop(item, point) {
      const next = changed(item, point);
      if (next && !disabled && !busy) edit?.(next);
    },
    clear() {
      setPreview(undefined);
      setGhost(undefined);
    },
  });

  const cancelDrag = useEffectEvent(cancel);
  useLayoutEffect(() => {
    if (disabled) cancelDrag();
    // A mouse drag retains its captured revision across a refresh.
    else if (busy) cancelDrag("touch");
  }, [busy, disabled]);

  function selectScale(entry: keyof typeof scales) {
    setScale(entry);
    setOffset(0);
  }

  useRoadmapTouch(roadmap, scroll, cancel, ({ direction, midpoint }) => {
    const entry = scaleNames[scaleNames.indexOf(scale) + direction];
    const header = datesHeader.current?.getBoundingClientRect();
    if (!entry || !header?.width) return;
    const anchor = Math.min(1, Math.max(0, (midpoint - header.left) / header.width)) * 6;
    const focus = ((offset - 2 + anchor) * scales[scale]) / scales[entry];
    // The toolbar moves in whole intervals, so keep the focus date inside the rounded range.
    const first = Math.min(
      Math.floor(focus),
      Math.max(Math.ceil(focus - 6), Math.round(focus - anchor))
    );
    setScale(entry);
    setOffset(first + 2);
  });

  function barDrag(task: T, edge: Edge): DragHandlers {
    const handlers = drag({ task, edge, width: 0 });
    return {
      ...handlers,
      onPointerDown(event) {
        const width = event.currentTarget.closest(".timeline-track")?.getBoundingClientRect().width;
        if (width) drag({ task, edge, width }).onPointerDown?.(event);
      },
    };
  }

  function keyboard(event: KeyboardEvent<HTMLButtonElement>, task: T, edge: Edge) {
    if (busy) return;
    if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
    const days = (event.key === "ArrowLeft" ? -1 : 1) * (event.shiftKey ? 7 : 1);
    event.preventDefault();
    edit?.(shift(task, edge, days));
  }

  function select(task: T) {
    if (matchMedia("(max-width: 840px)").matches) dates?.(task);
    else open?.(task);
  }

  function rowLabel(task: T) {
    const action = rowAction?.(task);
    const heading = label ? (
      label(task)
    ) : (
      <button type="button" {...controls} className="task-name" onClick={() => select(task)}>
        {task.title}
      </button>
    );
    return action ? (
      <div className="timeline-task-label">
        {heading}
        {action}
      </div>
    ) : (
      heading
    );
  }

  function predecessorNames(task: T) {
    return (task.dependencies ?? []).flatMap((id) => {
      const predecessor = lookup.get(id);
      return predecessor ? [predecessor.title] : [];
    });
  }

  function barActions(task: T, showStart: boolean, showEnd: boolean, point: boolean) {
    const deps = predecessorNames(task);
    return (
      <>
        <button
          type="button"
          {...controls}
          className="timeline-move"
          aria-label={`Open ${task.title}, ${dateDescription(task)}${deps.length ? `, depends on ${deps.join(", ")}` : ""}`}
          aria-description={task.status}
          title="Drag or press Left and Right to move"
          onClick={() => select(task)}
          onKeyDown={(event) => keyboard(event, task, "move")}
          {...barDrag(task, "move")}
        >
          {deps.length > 0 && !point && <ArrowDownRight size={13} aria-hidden />}
        </button>
        {showStart && (
          <button
            type="button"
            {...controls}
            className="timeline-resize start"
            aria-label={`Change start date for ${task.title}`}
            title="Drag or press Left and Right to change the start"
            onClick={() => dates?.(task)}
            onKeyDown={(event) => keyboard(event, task, "start")}
            {...barDrag(task, "start")}
          />
        )}
        {showEnd && (
          <button
            type="button"
            {...controls}
            className="timeline-resize due"
            aria-label={`Change due date for ${task.title}`}
            title="Drag or press Left and Right to change the due date"
            onClick={() => dates?.(task)}
            onKeyDown={(event) => keyboard(event, task, "due")}
            {...barDrag(task, "due")}
          />
        )}
      </>
    );
  }

  return (
    <div className={printTitle ? "roadmap roadmap-print" : "roadmap"} ref={roadmap}>
      {printTitle && <h2 className="roadmap-print-title">{printTitle}</h2>}
      <div className="timeline-tools">
        <fieldset className="segmented" aria-label="Roadmap scale">
          {scaleNames.map((entry) => (
            <button
              type="button"
              key={entry}
              aria-pressed={scale === entry}
              onClick={() => selectScale(entry)}
            >
              {entry}
            </button>
          ))}
        </fieldset>
        <button
          type="button"
          className="icon-button"
          aria-label="Earlier dates"
          onClick={() => setOffset(offset - 1)}
        >
          <ChevronLeft size={16} />
        </button>
        <button type="button" className="control" onClick={() => setOffset(0)}>
          Today
        </button>
        <button
          type="button"
          className="icon-button"
          aria-label="Later dates"
          onClick={() => setOffset(offset + 1)}
        >
          <ChevronRight size={16} />
        </button>
        <RoadmapExport title={printTitle} timeline={timeline} />
        {conflicts > 0 && (
          <span className="risk" role="status">
            {conflicts} dependency {conflicts === 1 ? "conflict" : "conflicts"}
          </span>
        )}
        <RoadmapGroupPicker fields={grouping} value={groupBy} onChange={setGroupBy} />
        {scheduleAction}
      </div>
      {dated.length > 0 && (
        <section
          className="timeline-status-key"
          aria-label={`Roadmap ${itemLabel.toLowerCase()} statuses`}
        >
          {statuses.map((status) => (
            <span key={status}>
              <span className="timeline-status-swatch" data-status={status} aria-hidden />
              {status}
            </span>
          ))}
        </section>
      )}
      <RoadmapSchedule
        tasks={tasks}
        itemLabel={itemLabel}
        label={label}
        predecessors={predecessorNames}
        dates={dates}
        disabled={disabled || busy}
      />
      <div className="timeline-scroll" ref={scroll}>
        <div className="timeline" ref={timeline}>
          <div className="timeline-row timeline-caption">
            <strong>{rowCaptions[itemLabel]}</strong>
            <div className="timeline-dates" ref={datesHeader}>
              {Array.from({ length: 6 }, (_, index) =>
                dateAt(origin + index * scales[scale] * dayMs)
              ).map((date) => (
                <span key={date}>{formatDate(date)}</span>
              ))}
            </div>
          </div>
          {project && (
            <ProjectSummary
              project={project}
              tasks={dated}
              position={position}
              range={range}
              todayPosition={todayPosition}
            />
          )}
          <div className="timeline-body">
            <TimelineLinks rows={rows.map(({ task }) => task)} position={position} range={range} />
            {!dated.length && (
              <div className="timeline-row">
                <span>No scheduled {itemLabel.toLowerCase()}s</span>
                <div className="timeline-track" />
              </div>
            )}
            {rows.map((entry) => {
              const { task } = entry;
              if (!task) {
                return (
                  <div
                    className="timeline-row timeline-group-heading"
                    key={`group:${entry.heading}`}
                  >
                    <h3>{entry.heading}</h3>
                    <div className="timeline-track" />
                  </div>
                );
              }
              const { start, end, point } = timelinePlacement(task, position, range);
              const dragging = preview?.id === task.id;
              const inRange = (end > 0 && start < 1) || dragging;
              return (
                <div className="timeline-row" key={entry.key}>
                  {rowLabel(task)}
                  <div className="timeline-track">
                    {showToday && (
                      <span className="today-line" style={{ left: `${todayPosition * 100}%` }} />
                    )}
                    {inRange && (
                      <div
                        className="timeline-bar"
                        data-timeline-task={task.id}
                        data-dependency-target={predecessorTarget === task.id || undefined}
                        data-status={task.status}
                        data-point={point || undefined}
                        title={`${task.status}, ${dateDescription(task)}`}
                        data-moving={dragging}
                        style={
                          point
                            ? { left: `${Math.min(1, Math.max(0, start)) * 100}%` }
                            : barStyle(start, end)
                        }
                      >
                        {edit ? (
                          barActions(task, start >= 0 || dragging, end <= 1 || dragging, point)
                        ) : (
                          <span className="sr-only">{task.status}</span>
                        )}
                      </div>
                    )}
                  </div>
                </div>
              );
            })}
          </div>
        </div>
      </div>
      {undated.length > 0 && (
        <div className="undated">
          <strong>Without Dates</strong>
          {undated.map((task) =>
            label ? (
              <div key={task.id}>{label(task)}</div>
            ) : (
              <button
                type="button"
                {...controls}
                className="control timeline-schedule"
                key={task.id}
                aria-label={`Schedule ${task.title}`}
                onClick={() => dates?.(task)}
                {...drag({ task, edge: "schedule", width: 0 })}
              >
                {task.title}
              </button>
            )
          )}
        </div>
      )}
      {ghost && (
        <div
          className="drag-preview"
          aria-hidden="true"
          style={{ left: ghost.point.x, top: ghost.point.y }}
        >
          {ghost.title}
          {preview?.due && ` · ${formatDate(preview.due)}`}
        </div>
      )}
    </div>
  );
}
