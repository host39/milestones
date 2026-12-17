import {
  type BoardSwimlaneDto,
  createViewRequestSchema,
  type ProjectDto,
  type ViewDto,
} from "@milestones/contracts";
import { ApiError } from "@web/api/errors";
import { createView, deleteView, PlanningProjectArchivedError, patchView } from "@web/api/planning";
import { BoardColumnField } from "@web/planning/board-column-field";
import { ConnectionStatus, type PlanningWriteAccess } from "@web/planning/connection";
import { unauthorized, type usePlanning } from "@web/planning/data";
import { ViewLayoutField } from "@web/planning/view-layout";
import { ViewSortFields } from "@web/planning/view-sort";
import { Modal } from "@web/workspace/controls";
import { type FormEvent, useEffect, useLayoutEffect, useRef, useState } from "react";

type Props = {
  project: ProjectDto;
  initial?: ViewDto;
  canDelete: boolean;
  close: () => void;
  saved: (id?: string, filterChanged?: boolean) => void;
  refresh: ReturnType<typeof usePlanning>["refresh"];
  expire: () => void;
  writeAccess: PlanningWriteAccess;
};

type State = "editing" | "saving" | "stale" | "refreshing" | "review" | "unavailable";

function failureMessage(error: unknown) {
  if (
    error instanceof PlanningProjectArchivedError ||
    (error instanceof ApiError && error.status === 422)
  )
    return "This view can’t be changed. Refresh to check the available views.";
  if (error instanceof ApiError && [404, 409, 412].includes(error.status))
    return "The view changed. Refresh to review your changes.";
  return "Couldn’t confirm the change. Refresh to check the saved views.";
}

function sameSort(left: ViewDto["sort"], right: ViewDto["sort"]) {
  return (
    left.length === right.length &&
    left.every(
      ({ field, direction }, index) =>
        field === right[index].field && direction === right[index].direction
    )
  );
}

type ViewDraft = Pick<
  ViewDto,
  "title" | "layout" | "filter" | "sort" | "boardColumnFieldId" | "boardSwimlane"
>;
const swimlanes = [
  ["none", "None"],
  ["priority", "Priority"],
] as const;

function viewChanges(view: ViewDto | undefined, draft: ViewDraft, showBoardSettings: boolean) {
  const { title, layout, filter, sort, boardColumnFieldId, boardSwimlane } = draft;
  return {
    ...(title !== view?.title && { title }),
    ...(layout !== view?.layout && { layout }),
    ...(!sameSort(sort, view?.sort ?? []) && { sort }),
    ...(filter.trim() !== (view?.filter ?? "") && { filter }),
    ...(showBoardSettings &&
      boardColumnFieldId !== view?.boardColumnFieldId && { boardColumnFieldId }),
    ...(showBoardSettings && boardSwimlane !== view?.boardSwimlane && { boardSwimlane }),
  };
}

function useViewEditor({
  project,
  initial,
  canDelete,
  close,
  saved,
  refresh,
  expire,
  writeAccess,
}: Props) {
  const [view, setView] = useState(initial);
  const [title, setTitle] = useState(initial?.title ?? "");
  const [filter, setFilter] = useState(initial?.filter ?? "");
  const [layout, setLayout] = useState(initial?.layout ?? "table");
  const [columnField, setColumnField] = useState(initial?.boardColumnFieldId ?? null);
  const [boardSwimlane, setSwimlane] = useState<BoardSwimlaneDto>(initial?.boardSwimlane ?? "none");
  const [sort, setSort] = useState<ViewDto["sort"]>(initial?.sort ?? []);
  const [state, setState] = useState<State>("editing");
  const [confirm, setConfirm] = useState(false);
  const [error, setError] = useState("");
  const pending = useRef<AbortController | null>(null);
  // Browser history can change the active filter while the editor is saving.
  const onSaved = useRef(saved);
  useLayoutEffect(() => {
    onSaved.current = saved;
  }, [saved]);
  useEffect(() => () => pending.current?.abort(), []);

  const busy = state === "saving" || state === "refreshing";
  const editable =
    !writeAccess.availability && !project.archived && ["editing", "review"].includes(state);
  const trimmed = title.trim();
  const showBoardSettings = view?.layout === "board" && layout === "board";
  const patch = viewChanges(
    view,
    { title: trimmed, layout, filter, sort, boardColumnFieldId: columnField, boardSwimlane },
    showBoardSettings
  );
  const changed = Object.keys(patch).length > 0;
  let notice = "";
  if (state === "review") notice = "Review your changes against the current view before saving.";
  else if (view && changed && editable) notice = "Unsaved changes";

  function failed(error: unknown) {
    if (unauthorized(error)) return expire();
    setConfirm(false);
    if (error instanceof ApiError && error.status === 400) {
      setError(error.field ? error.message : "Check the view settings.");
      setState(state === "review" ? "review" : "editing");
      return;
    }
    setError(failureMessage(error));
    setState("stale");
  }

  async function reload() {
    setState("refreshing");
    setError("");
    const data = await refresh();
    if (!data) {
      setError("Couldn’t refresh the views. Try again.");
      setState("stale");
      return;
    }
    if (!view) return close();
    const latest = data.views.find((item) => item.id === view.id);
    if (!latest || data.project?.archived !== false) {
      setError("This view is no longer available to edit.");
      setState("unavailable");
      return;
    }
    setView(latest);
    setTitle(patch.title ?? latest.title);
    setLayout(patch.layout ?? latest.layout);
    setSort(patch.sort ?? latest.sort);
    setSwimlane(patch.boardSwimlane ?? latest.boardSwimlane);
    setFilter(patch.filter ?? latest.filter);
    setColumnField(
      patch.boardColumnFieldId === undefined ? latest.boardColumnFieldId : patch.boardColumnFieldId
    );
    setState("review");
  }

  async function mutate(
    operation: (signal: AbortSignal) => Promise<string | undefined>,
    filterChanged = false
  ) {
    if (!editable || pending.current || !writeAccess.canWrite()) return;
    const request = new AbortController();
    pending.current = request;
    setState("saving");
    setError("");
    try {
      const id = await operation(request.signal);
      if (!request.signal.aborted) onSaved.current(id, filterChanged);
    } catch (error) {
      if (!request.signal.aborted) failed(error);
    } finally {
      pending.current = null;
    }
  }

  function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!changed) return;
    const input = createViewRequestSchema.safeParse({
      title: trimmed,
      layout,
      filter: patch.filter,
      sort: patch.sort,
    });
    if (!input.success)
      return setError(
        input.error.issues[0]?.path[0] === "filter"
          ? "Enter a default task filter with at most 2048 characters."
          : "Check the view settings."
      );
    return mutate(async (signal) => {
      const result = view
        ? await patchView(view, patch, signal)
        : await createView(project.id, input.data, signal);
      return result.id;
    }, patch.filter !== undefined);
  }

  function remove() {
    if (!view || !canDelete || !confirm) return;
    return mutate(async (signal) => {
      await deleteView(view, signal);
      return undefined;
    });
  }

  return {
    view,
    title,
    setTitle,
    layout,
    setLayout,
    showBoardSettings,
    boardSwimlane,
    setSwimlane,
    columnField,
    setColumnField,
    sort,
    setSort,
    filter,
    setFilter,
    state,
    confirm,
    setConfirm,
    error,
    notice,
    busy,
    editable,
    changed,
    reload,
    save,
    remove,
  };
}

export function ViewEditor(props: Props) {
  const { canDelete, close } = props;
  const {
    view,
    title,
    setTitle,
    layout,
    setLayout,
    showBoardSettings,
    boardSwimlane,
    setSwimlane,
    columnField,
    setColumnField,
    sort,
    setSort,
    filter,
    setFilter,
    state,
    confirm,
    setConfirm,
    error,
    notice,
    busy,
    editable,
    changed,
    reload,
    save,
    remove,
  } = useViewEditor(props);

  const [name, saveLabel] = view ? ["Edit View", "Save Changes"] : ["New View", "Create View"];
  const boardSettings = showBoardSettings && (
    <>
      <BoardColumnField
        projectId={props.project.id}
        value={columnField}
        change={setColumnField}
        disabled={!editable}
        expire={props.expire}
      />
      <label>
        Swimlanes
        <select
          value={boardSwimlane}
          disabled={!editable}
          onChange={(event) => setSwimlane(swimlanes[event.currentTarget.selectedIndex][0])}
        >
          {swimlanes.map(([value, name]) => (
            <option key={value} value={value}>
              {name}
            </option>
          ))}
        </select>
      </label>
    </>
  );
  return (
    <Modal title={name} variant="small-dialog" close={() => !busy && close()}>
      <ConnectionStatus availability={props.writeAccess.availability} />
      {confirm ? (
        <div className="dialog-form">
          <p>Delete “{view?.title}” from this project?</p>
          <div className="form-actions">
            <button
              type="button"
              className="control"
              onClick={() => setConfirm(false)}
              disabled={busy}
            >
              Cancel
            </button>
            <button
              type="button"
              className="primary"
              onClick={remove}
              disabled={busy || !canDelete || Boolean(props.writeAccess.availability)}
            >
              {busy ? "Deleting…" : "Delete View"}
            </button>
          </div>
        </div>
      ) : (
        <form className="dialog-form" onSubmit={save}>
          <label>
            View Name
            <input
              required
              value={title}
              disabled={!editable}
              onChange={(event) => setTitle(event.target.value)}
            />
          </label>
          <ViewLayoutField value={layout} onChange={setLayout} disabled={!editable} />
          {boardSettings}
          <ViewSortFields value={sort} onChange={setSort} disabled={!editable} />
          <label>
            Default Task Filter
            <input
              type="search"
              value={filter}
              disabled={!editable}
              placeholder='status:"In Progress"'
              onChange={(event) => setFilter(event.currentTarget.value)}
            />
          </label>
          {notice && <p role="status">{notice}</p>}
          {error && <p role="alert">{error}</p>}
          <div className="form-actions">
            {view && canDelete && editable && (
              <button type="button" className="control" onClick={() => setConfirm(true)}>
                Delete View
              </button>
            )}
            <button type="button" className="control" disabled={busy} onClick={close}>
              Discard
            </button>
            {state === "stale" && (
              <button
                type="button"
                className="control"
                onClick={reload}
                disabled={Boolean(props.writeAccess.availability)}
              >
                Refresh
              </button>
            )}
            {(editable || state === "saving" || props.writeAccess.availability) && (
              <button type="submit" className="primary" disabled={!editable || !changed}>
                {busy ? "Saving…" : saveLabel}
              </button>
            )}
          </div>
        </form>
      )}
    </Modal>
  );
}
