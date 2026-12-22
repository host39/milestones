import { roadmapDatesSchema } from "@milestones/contracts";
import {
  type Account,
  type Acknowledgement,
  code,
  needsSession,
  type SavedRoadmap,
  type Schedule,
  saveDates,
} from "@web/android/api";
import { ViewTitle } from "@web/android/tasks";
import { ConnectionStatus } from "@web/planning/connection";
import { taskStatus } from "@web/planning/lists";
import { Modal } from "@web/workspace/controls";
import { Roadmap } from "@web/workspace/roadmap";
import { useLayoutEffect, useRef, useState } from "react";

type View = SavedRoadmap["view"];
type Row = SavedRoadmap["items"][number];
type Draft = { view: View; row: Row; dates: Schedule; error?: string };

function single(view: View) {
  return view.roadmapStartFieldId !== null && view.roadmapStartFieldId === view.roadmapEndFieldId;
}

function changed(row: Row, dates: Schedule) {
  return row.start !== dates.start || row.end !== dates.end;
}

// The owner-keyed reader retains drafts and pending writes across foreground verification.
export function useRoadmapDates(
  account: Account,
  recheck: () => void,
  reload: (revision: string, saved?: Acknowledgement) => void
) {
  const [draft, update] = useState<Draft>();
  const [saving, setSaving] = useState(false);
  const pending = useRef(false);
  useLayoutEffect(
    () => () => {
      pending.current = false;
    },
    []
  );

  function failed(failure: unknown, { view, row, dates }: Draft) {
    if (!pending.current) return;
    if (needsSession(failure)) return recheck();
    const error = ["CONFLICT", "MISSING"].includes(code(failure) ?? "")
      ? "The Roadmap changed. Review the current dates."
      : "Couldn’t confirm the save. Check the current dates before trying again.";
    update({ view, row, dates, error });
    reload(view.revision);
  }

  async function save({ view, row, dates }: Draft) {
    if (pending.current || !navigator.onLine || document.hidden || !changed(row, dates)) return;
    pending.current = true;
    setSaving(true);
    try {
      const result = await saveDates(account, view, row, dates);
      if (!pending.current) return;
      update(undefined);
      reload(view.revision, result);
    } catch (failure) {
      failed(failure, { view, row, dates });
    } finally {
      pending.current = false;
      setSaving(false);
    }
  }

  return { draft, update, saving, save };
}

type Editor = ReturnType<typeof useRoadmapDates>;

export function ProjectRoadmap({
  roadmap,
  editor,
  busy,
}: {
  roadmap: SavedRoadmap;
  editor: Editor;
  busy: boolean;
}) {
  const { view } = roadmap;
  const items = roadmap.items.map((row) => ({
    id: row.id,
    title: row.title,
    status: taskStatus[row.status],
    start: row.start ?? "",
    due: row.end ?? "",
    roadmap,
    row,
  }));
  type Item = (typeof items)[number];

  function open(item: Item) {
    if (busy || item.roadmap !== roadmap) return;
    const { row } = item;
    editor.update({ view, row, dates: { start: row.start, end: row.end } });
  }

  function edit(item: Item) {
    if (busy || item.roadmap !== roadmap) return;
    const { row } = item;
    const dates = { start: item.start || null, end: item.due || null };
    if (single(view)) {
      const moved = dates.start !== row.start ? dates.start : dates.end;
      dates.start = dates.end = moved;
    }
    void editor.save({ view, row, dates });
  }

  return (
    <>
      <ViewTitle title={view.title} />
      <Roadmap
        tasks={items}
        allTasks={items}
        disabled={busy}
        open={open}
        dates={open}
        edit={edit}
      />
    </>
  );
}

function currentRow({ view, row }: Draft, current?: SavedRoadmap | null) {
  if (
    !current ||
    current.view.id !== view.id ||
    current.view.roadmapStartFieldId !== view.roadmapStartFieldId ||
    current.view.roadmapEndFieldId !== view.roadmapEndFieldId ||
    BigInt(current.view.revision) < BigInt(view.revision)
  )
    return;
  return current.items.find(
    (item) => item.id === row.id && BigInt(item.revision) >= BigInt(row.revision)
  );
}

function dateStatus(
  current: SavedRoadmap | null | undefined,
  latest: Row | undefined,
  review: boolean
) {
  if (current === undefined) return "Loading…";
  if (!latest) return "These dates are no longer available. Close and refresh the Roadmap.";
  if (review) return `Current Start ${latest.start ?? "unset"}, Due ${latest.end ?? "unset"}.`;
}

export function RoadmapEditor({
  current,
  editor: { draft, update, save, saving },
  online,
}: {
  current?: SavedRoadmap | null;
  editor: Editor;
  online: boolean;
}) {
  if (!draft) return null;
  const { view, dates, row, error } = draft;
  const latest = currentRow(draft, current);
  const review = Boolean(
    error || latest?.revision !== row.revision || current?.view.revision !== view.revision
  );
  const status = dateStatus(current, latest, review);
  const invalid = !roadmapDatesSchema.safeParse({ taskRevision: row.revision, ...dates }).success;
  const locked = !latest || !online || saving;
  const close = () => {
    if (!saving) update(undefined);
  };

  function field(key: keyof Schedule, label: string) {
    return (
      <label>
        {label}
        <input
          type="date"
          disabled={locked}
          value={dates[key] ?? ""}
          onChange={(event) => {
            const value = event.currentTarget.value || null;
            const next = single(view) ? { start: value, end: value } : { ...dates, [key]: value };
            update({ view, row, dates: next, error });
          }}
        />
      </label>
    );
  }

  return (
    <Modal title="Roadmap Dates" variant="date-sheet small-dialog" close={close}>
      <div className="dialog-form">
        <h3>{latest?.title ?? row.title}</h3>
        {!online && <ConnectionStatus availability={{ status: "offline" }} />}
        <div className="date-fields">
          {field("start", "Start")}
          {field("end", "Due")}
        </div>
        {invalid && <p role="alert">Enter valid dates with Due on or after Start.</p>}
        {error && <p role="alert">{error}</p>}
        {status && <p role="status">{status}</p>}
        <div className="form-actions">
          <button type="button" className="control" disabled={saving} onClick={close}>
            Cancel
          </button>
          <button
            type="button"
            className="primary"
            disabled={locked || invalid || !changed(latest, dates)}
            onClick={() => latest && current && save({ view: current.view, row: latest, dates })}
          >
            {saving ? "Saving…" : review ? "Save Draft" : "Save Dates"}
          </button>
        </div>
      </div>
    </Modal>
  );
}
