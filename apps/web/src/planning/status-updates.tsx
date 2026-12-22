import type { RoleDto, SaveStatusUpdateRequest, StatusUpdateDto } from "@milestones/contracts";
import type { SharedItem } from "@web/api/sharing";
import { canEdit } from "@web/api/sharing";
import {
  addStatusUpdate,
  changeStatusUpdate,
  deleteStatusUpdate,
  listLatestUpdates,
  listStatusUpdates,
} from "@web/api/status-updates";
import { ConnectionStatus, type PlanningWriteAccess } from "@web/planning/connection";
import { Pagination, pageSize } from "@web/planning/pagination";
import { SectionStatus, useSection } from "@web/planning/task-section";
import { Modal } from "@web/workspace/controls";
import { formatDate } from "@web/workspace/model";
import { Activity, Pencil, Trash2 } from "lucide-react";
import { createContext, type FormEvent, useCallback, useContext, useEffect, useState } from "react";
import Markdown from "react-markdown";

type State = StatusUpdateDto["state"];
const states = {
  onTrack: "On Track",
  atRisk: "At Risk",
  offTrack: "Off Track",
  complete: "Complete",
} satisfies Record<State, string>;
const stateNames: State[] = ["onTrack", "atRisk", "offTrack", "complete"];
const when = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });
const noteLimit = 2000;
const empty: SaveStatusUpdateRequest = { state: "onTrack", note: "", start: null, target: null };

type Latest = ReadonlyMap<string, StatusUpdateDto>;
/** The newest update of each goal and project, by its ID. */
export const LatestUpdates = createContext<Latest>(new Map());

/** The updates only decorate the lists, so a failed read leaves them as they were. */
export function useLatestUpdates(owner: string, refreshed: unknown) {
  const [latest, setLatest] = useState<Latest>(new Map());
  // biome-ignore lint/correctness/useExhaustiveDependencies: a refresh reads the updates again
  useEffect(() => {
    if (!refreshed) return;
    const request = new AbortController();
    void listLatestUpdates({ owner, signal: request.signal }).then(
      (updates) => {
        if (!request.signal.aborted)
          setLatest(new Map(updates.map((update) => [update.itemId, update])));
      },
      () => undefined
    );
    return () => request.abort();
  }, [owner, refreshed]);
  return latest;
}

export function UpdateState({ state }: { state: State }) {
  const good = state === "onTrack" || state === "complete";
  return <small className={good ? "on-track" : "risk"}>{states[state]}</small>;
}

/** The state someone gave a goal or project last. */
export function LatestState({ id }: { id: string }) {
  const update = useContext(LatestUpdates).get(id);
  return update ? <UpdateState state={update.state} /> : null;
}

type Props = {
  item: SharedItem;
  role: RoleDto;
  owner: string;
  access: PlanningWriteAccess;
  expire: () => void;
};

/** How a goal or project is going, in the words of its owner and editors. */
export function UpdatesAction({
  disabled,
  changed,
  ...props
}: Props & { disabled: boolean; changed: () => void }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button type="button" className="control" disabled={disabled} onClick={() => setOpen(true)}>
        <Activity size={15} aria-hidden /> Updates
      </button>
      {open && (
        <Modal
          title="Status Updates"
          variant="small-dialog"
          close={() => {
            setOpen(false);
            changed();
          }}
        >
          <Updates {...props} />
        </Modal>
      )}
    </>
  );
}

function Updates({ item, role, owner, access, expire }: Props) {
  const { kind, id } = item;
  const [offset, setOffset] = useState(0);
  const [editing, setEditing] = useState<StatusUpdateDto>();
  const read = useCallback(
    (signal: AbortSignal) =>
      listStatusUpdates({ kind, id }, { limit: pageSize, offset }, { owner, signal }),
    [kind, id, owner, offset]
  );
  const { data, busy, error, change, retry } = useSection(read, expire);
  if (access.availability)
    return (
      <div className="dialog-form">
        <ConnectionStatus availability={access.availability} />
      </div>
    );
  if (!data || data === "failed")
    return (
      <div className="dialog-form">
        <SectionStatus data={data} name="updates" retry={retry} />
      </div>
    );
  const changes = (update: StatusUpdateDto) =>
    canEdit(role) && (role === "owner" || update.authorId === owner);
  return (
    <div className="dialog-form">
      {canEdit(role) && (
        <UpdateForm
          key={editing?.id ?? "new"}
          initial={editing}
          busy={busy}
          cancel={() => setEditing(undefined)}
          save={async (input) => {
            const saved = await change((signal) =>
              editing
                ? changeStatusUpdate(editing, input, { owner, signal })
                : addStatusUpdate(item, input, { owner, signal })
            );
            if (saved) setEditing(undefined);
            return saved;
          }}
        />
      )}
      {error && <p role="alert">{error}</p>}
      {!data.items.length && <p className="empty">No updates yet</p>}
      <ul className="comment-list" aria-label="Updates">
        {data.items.map((update) => (
          <li key={update.id}>
            <header>
              <UpdateState state={update.state} />
              <strong dir="auto">{update.authorName ?? "Former member"}</strong>
              <time dateTime={update.createdAt}>{when.format(new Date(update.createdAt))}</time>
              {update.editedAt && <small>Edited</small>}
              {changes(update) && (
                <span className="update-actions">
                  <button
                    type="button"
                    className="icon-button"
                    aria-label="Edit Update"
                    title="Edit"
                    disabled={busy}
                    onClick={() => setEditing(update)}
                  >
                    <Pencil size={14} aria-hidden />
                  </button>
                  <button
                    type="button"
                    className="icon-button"
                    aria-label="Delete Update"
                    title="Delete"
                    disabled={busy}
                    onClick={() => {
                      if (editing?.id === update.id) setEditing(undefined);
                      void change((signal) => deleteStatusUpdate(update, { owner, signal }));
                    }}
                  >
                    <Trash2 size={14} aria-hidden />
                  </button>
                </span>
              )}
            </header>
            {(update.start || update.target) && (
              <small>
                {[
                  update.start && `Starts ${formatDate(update.start)}`,
                  update.target && `Target ${formatDate(update.target)}`,
                ]
                  .filter(Boolean)
                  .join(", ")}
              </small>
            )}
            {update.note && (
              <div className="update-note" dir="auto">
                <Markdown skipHtml disallowedElements={["img", "a"]} unwrapDisallowed>
                  {update.note}
                </Markdown>
              </div>
            )}
          </li>
        ))}
      </ul>
      <Pagination offset={offset} total={data.total} select={setOffset} disabled={busy} />
    </div>
  );
}

function UpdateForm({
  initial,
  busy,
  cancel,
  save,
}: {
  initial?: StatusUpdateDto;
  busy: boolean;
  cancel: () => void;
  save: (input: SaveStatusUpdateRequest) => Promise<boolean>;
}) {
  const [draft, setDraft] = useState<SaveStatusUpdateRequest>(
    initial
      ? { state: initial.state, note: initial.note, start: initial.start, target: initial.target }
      : empty
  );
  const { state, note, start, target } = draft;
  const long = Array.from(note.trim()).length > noteLimit;
  const reversed = Boolean(start && target && start > target);
  async function submit(event: FormEvent) {
    event.preventDefault();
    if (!long && !reversed && (await save(draft)) && !initial) setDraft(empty);
  }
  return (
    <form className="update-form" onSubmit={(event) => void submit(event)}>
      <label>
        Status
        <select
          value={state}
          onChange={(event) =>
            setDraft({ ...draft, state: stateNames[event.currentTarget.selectedIndex] })
          }
        >
          {stateNames.map((name) => (
            <option key={name} value={name}>
              {states[name]}
            </option>
          ))}
        </select>
      </label>
      {(["start", "target"] as const).map((field) => (
        <label key={field}>
          {field === "start" ? "Start" : "Target"}
          <input
            type="date"
            value={draft[field] ?? ""}
            onChange={(event) => setDraft({ ...draft, [field]: event.currentTarget.value || null })}
          />
        </label>
      ))}
      <label className="update-text">
        Note
        <textarea
          rows={3}
          value={note}
          placeholder="Markdown"
          onChange={(event) => setDraft({ ...draft, note: event.currentTarget.value })}
        />
      </label>
      {long && <p role="status">Use up to 2,000 characters.</p>}
      {reversed && <p role="status">The start date cannot be after the target date.</p>}
      <div className="form-actions">
        {initial && (
          <button type="button" className="control" disabled={busy} onClick={cancel}>
            Cancel
          </button>
        )}
        <button type="submit" className="primary" disabled={busy || long || reversed}>
          {initial ? "Save Update" : "Post Update"}
        </button>
      </div>
    </form>
  );
}
