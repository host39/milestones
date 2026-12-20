import {
  TABLE_COLUMN_MAX_WIDTH,
  TABLE_COLUMN_MIN_WIDTH,
  type ViewDto,
} from "@milestones/contracts";
import { ApiError } from "@web/api/errors";
import type { PlanningWriteAccess } from "@web/planning/connection";
import type { usePlanning } from "@web/planning/data";
import { usePointerDrag } from "@web/workspace/pointer-drag";
import { GripVertical } from "lucide-react";
import { useRef, useState } from "react";

type Widths = ViewDto["tableColumnWidths"];
type Column = { id: string; title: string; defaultWidth: number };
type Drag = { column: Column; revision: string; start: number };

const builtInColumns: Column[] = [
  { id: "title", title: "Task", defaultWidth: 288 },
  { id: "priority", title: "Priority", defaultWidth: 112 },
  { id: "status", title: "Status", defaultWidth: 128 },
  { id: "due", title: "Due", defaultWidth: 104 },
];
const customColumnWidth = 152;
const stale = "The saved view changed. Reload widths before making another change.";

function boundedWidth(width: number) {
  return Math.min(TABLE_COLUMN_MAX_WIDTH, Math.max(TABLE_COLUMN_MIN_WIDTH, Math.round(width)));
}

function saveIssue(error: unknown) {
  return error instanceof ApiError && [404, 409, 412].includes(error.status)
    ? stale
    : "Couldn’t confirm the column widths. Reload widths to check what was saved.";
}

export function useTableWidths({
  view,
  archived,
  disabled,
  writeAccess,
  saveWidths,
  refresh,
}: {
  view: ViewDto;
  archived: boolean;
  disabled: boolean;
  writeAccess: PlanningWriteAccess;
  saveWidths: ReturnType<typeof usePlanning>["saveWidths"];
  refresh: ReturnType<typeof usePlanning>["refresh"];
}) {
  const toggleButton = useRef<HTMLButtonElement>(null);
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState<{ revision: string; widths: Widths }>();
  const [preview, setPreview] = useState<{ id: string; width: number; revision: string }>();
  const [failure, setFailure] = useState("");
  const [pending, setPending] = useState<"saving" | "refreshing">();
  const issue =
    failure || (pending !== "saving" && draft && draft.revision !== view.revision ? stale : "");
  const locked = archived || disabled || Boolean(writeAccess.availability || pending);
  const blocked = locked || Boolean(issue);
  const display = !issue && draft ? draft.widths : view.tableColumnWidths;

  function width(column: Column) {
    return preview?.id === column.id && preview.revision === view.revision
      ? preview.width
      : (display[column.id] ?? column.defaultWidth);
  }

  function stage(widths: Widths) {
    const saved = view.tableColumnWidths;
    const entries = Object.entries(widths);
    const changed =
      entries.length !== Object.keys(saved).length ||
      entries.some(([column, next]) => next !== saved[column]);
    setDraft(changed ? { revision: view.revision, widths } : undefined);
  }

  function resize({ column, revision, start }: Drag, next: number) {
    if (blocked || !writeAccess.canWrite()) return;
    if (revision !== view.revision) return setFailure(stale);
    if (next !== start) stage({ ...display, [column.id]: next });
  }

  const { handlers } = usePointerDrag<Drag>({
    preview({ column, start, revision }, { dx }) {
      if (!blocked && revision === view.revision)
        setPreview({ id: column.id, width: boundedWidth(start + dx), revision });
    },
    drop(item, { dx }) {
      resize(item, boundedWidth(item.start + dx));
    },
    clear: () => setPreview(undefined),
  });

  function heading(column: Column) {
    const start = width(column);
    const item = { column, revision: view.revision, start };
    const drag = handlers(item);
    return (
      <span className="table-column-heading" key={column.id}>
        {column.title}
        {editing && column.title && (
          <span className="table-column-resize">
            <input
              type="range"
              min={TABLE_COLUMN_MIN_WIDTH}
              max={TABLE_COLUMN_MAX_WIDTH}
              value={start}
              aria-label={`Resize ${column.title} column`}
              aria-description="Use left and right arrow keys to resize. Home and End set the limits."
              aria-keyshortcuts="ArrowLeft ArrowRight Home End"
              aria-valuetext={`${start} pixels`}
              aria-disabled={blocked || undefined}
              title={`Resize ${column.title}`}
              {...drag}
              onPointerDown={(event) => {
                event.preventDefault();
                if (blocked) return;
                event.currentTarget.focus({ preventScroll: true });
                drag.onPointerDown?.(event);
              }}
              onChange={(event) => resize(item, event.currentTarget.valueAsNumber)}
              onKeyDown={(event) => {
                if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
                event.preventDefault();
                if (preview || blocked) return;
                const step = event.shiftKey ? 48 : 16;
                resize(item, boundedWidth(start + (event.key === "ArrowLeft" ? -step : step)));
              }}
            />
            <GripVertical size={16} aria-hidden />
          </span>
        )}
      </span>
    );
  }

  function clearDraft() {
    setDraft(undefined);
    requestAnimationFrame(() => {
      if (document.activeElement === document.body) toggleButton.current?.focus();
    });
  }

  async function save() {
    if (!draft || blocked || !writeAccess.canWrite()) return;
    setPending("saving");
    try {
      const result = await saveWidths(view, draft.widths);
      if (result) setFailure(saveIssue(result.error));
      else clearDraft();
    } finally {
      setPending(undefined);
    }
  }

  async function reload() {
    if (locked) return;
    setPending("refreshing");
    try {
      const next = await refresh();
      if (!next?.view || next.view.id !== view.id) {
        setFailure("Couldn’t reload the column widths. Try again.");
        return;
      }
      setFailure("");
      clearDraft();
    } finally {
      setPending(undefined);
    }
  }

  return {
    editing,
    focusable: editing || view.visibleFieldIds.length > 0 || Object.keys(display).length > 0,
    width,
    heading,
    toggle: !archived && (
      <button
        type="button"
        className="control"
        ref={toggleButton}
        aria-pressed={editing}
        disabled={locked || Boolean(draft || issue || preview)}
        onClick={() => setEditing(!editing)}
      >
        Resize Columns
      </button>
    ),
    actions: editing && (
      <WidthActions
        issue={issue}
        locked={locked || Boolean(preview)}
        dirty={Boolean(draft)}
        saving={pending === "saving"}
        canReset={Object.keys(display).length > 0}
        save={save}
        reload={reload}
        discard={clearDraft}
        reset={() => stage({})}
      />
    ),
  };
}

function WidthActions({
  issue,
  locked,
  dirty,
  saving,
  canReset,
  save,
  reload,
  discard,
  reset,
}: {
  issue: string;
  locked: boolean;
  dirty: boolean;
  saving: boolean;
  canReset: boolean;
  save: () => void;
  reload: () => void;
  discard: () => void;
  reset: () => void;
}) {
  if (issue)
    return (
      <div className="table-width-actions">
        <p role="alert">{issue}</p>
        <button type="button" className="control" disabled={locked} onClick={reload}>
          Reload Widths
        </button>
      </div>
    );
  return (
    <div className="table-width-actions">
      {dirty && (
        <>
          <span role="status">{saving ? "Saving column widths…" : "Unsaved column widths"}</span>
          <button type="button" className="primary" disabled={locked} onClick={save}>
            Save Widths
          </button>
          <button type="button" className="control" disabled={locked} onClick={discard}>
            Discard
          </button>
        </>
      )}
      <button type="button" className="control" disabled={locked || !canReset} onClick={reset}>
        Reset Widths
      </button>
    </div>
  );
}

export function tableColumns(fields: Pick<Column, "id" | "title">[], order: string[] = []) {
  const custom: Column[] = fields.map(({ id, title }) => ({
    id,
    title,
    defaultWidth: customColumnWidth,
  }));
  if (!order.length) return [...builtInColumns, ...custom];
  const available = new Map([...builtInColumns, ...custom].map((column) => [column.id, column]));
  const ordered = order.flatMap((id) => {
    const column = available.get(id);
    if (!column) return [];
    available.delete(id);
    return column;
  });
  return [...ordered, ...custom.filter(({ id }) => available.has(id))];
}
