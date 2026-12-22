import {
  type BoardSwimlaneDto,
  createViewRequestSchema,
  type FieldDto,
  type ProjectDto,
  type ViewDto,
} from "@milestones/contracts";
import { ApiError } from "@web/api/errors";
import {
  createView,
  deleteView,
  duplicateView,
  moveViewTab,
  PlanningProjectArchivedError,
  patchView,
} from "@web/api/planning";
import { BoardColumnField } from "@web/planning/board-column-field";
import { ConnectionStatus, type PlanningWriteAccess } from "@web/planning/connection";
import { readProjectFields, unauthorized, type usePlanning } from "@web/planning/data";
import { TableColumnSettings } from "@web/planning/table-column-settings";
import { ViewLayoutField } from "@web/planning/view-layout";
import { ViewSortFields } from "@web/planning/view-sort";
import { Modal } from "@web/workspace/controls";
import { type FormEvent, useEffect, useLayoutEffect, useRef, useState } from "react";

type Props = {
  project: ProjectDto;
  initial?: ViewDto;
  /** Someone else is in the project, so views can group by assignee. */
  shared: boolean;
  canDelete: boolean;
  canMoveEarlier: boolean;
  canMoveLater: boolean;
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
  | "title"
  | "layout"
  | "filter"
  | "sort"
  | "boardColumnFieldId"
  | "boardSwimlane"
  | "tableGrouping"
  | "tableColumns"
  | "visibleFieldIds"
>;
const swimlanes = [
  ["none", "None"],
  ["priority", "Priority"],
  ["assignee", "Assignee"],
] as const;

const rowGroupings = [
  ["none", "None"],
  ["status", "Status"],
  ["priority", "Priority"],
  ["assignee", "Assignee"],
] as const;

function viewChanges(view: ViewDto | undefined, draft: ViewDraft, showBoardSettings: boolean) {
  const {
    title,
    layout,
    filter,
    sort,
    boardColumnFieldId,
    boardSwimlane,
    tableGrouping,
    tableColumns,
    visibleFieldIds,
  } = draft;
  return {
    ...(title !== view?.title && { title }),
    ...(layout !== view?.layout && { layout }),
    ...(!sameSort(sort, view?.sort ?? []) && { sort }),
    ...(filter.trim() !== (view?.filter ?? "") && { filter }),
    ...(showBoardSettings &&
      boardColumnFieldId !== view?.boardColumnFieldId && { boardColumnFieldId }),
    ...(showBoardSettings && boardSwimlane !== view?.boardSwimlane && { boardSwimlane }),
    ...(view && layout === "table" && tableGrouping !== view.tableGrouping && { tableGrouping }),
    ...(view &&
      layout === "table" &&
      tableColumns.join(",") !== view.tableColumns.join(",") && {
        tableColumns,
      }),
    ...(view &&
      layout !== "roadmap" &&
      visibleFieldIds.join(",") !== view.visibleFieldIds.join(",") && { visibleFieldIds }),
  };
}

function reviewFields(view: ViewDto, latest: ViewDto, draft: string[], fields: FieldDto[]) {
  const baseline = new Set(view.visibleFieldIds);
  const local = new Set(draft);
  const persisted = new Set(latest.visibleFieldIds);
  return fields
    .map(({ id }) => id)
    .filter((id) => (baseline.has(id) === local.has(id) ? persisted.has(id) : local.has(id)))
    .sort();
}

function reviewColumns(view: ViewDto | undefined, latest: ViewDto, draft?: string[]) {
  const conflict =
    draft !== undefined && view?.tableColumns.join(",") !== latest.tableColumns.join(",");
  return {
    order: conflict ? latest.tableColumns : (draft ?? latest.tableColumns),
    error: conflict
      ? "The saved columns changed. Review the current column settings before editing them again."
      : "",
  };
}

function useViewEditor({
  project,
  initial,
  shared,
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
  const [tableGrouping, setTableGrouping] = useState<ViewDto["tableGrouping"]>(
    initial?.tableGrouping ?? "none"
  );
  const [tableColumns, setTableColumns] = useState(() => initial?.tableColumns ?? []);
  const [sort, setSort] = useState<ViewDto["sort"]>(initial?.sort ?? []);
  const [visibleFieldIds, setVisibleFieldIds] = useState(initial?.visibleFieldIds ?? []);
  const [choices, setChoices] = useState<{ view: ViewDto; data: FieldDto[] | "failed" }>();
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
  useEffect(() => {
    if (!view || layout === "roadmap" || choices?.view === view) return;
    const request = new AbortController();
    void readProjectFields(view.projectId, request.signal).then(
      (data) => {
        if (!request.signal.aborted) setChoices({ view, data });
      },
      (error: unknown) => {
        if (request.signal.aborted) return;
        if (unauthorized(error)) expire();
        else setChoices({ view, data: "failed" });
      }
    );
    return () => request.abort();
  }, [choices, expire, layout, view]);

  const busy = state === "saving" || state === "refreshing";
  const editable =
    !writeAccess.availability && !project.archived && ["editing", "review"].includes(state);
  const trimmed = title.trim();
  const showBoardSettings = view?.layout === "board" && layout === "board";
  const patch = viewChanges(
    view,
    {
      title: trimmed,
      layout,
      filter,
      sort,
      boardColumnFieldId: columnField,
      boardSwimlane,
      tableGrouping,
      tableColumns,
      visibleFieldIds,
    },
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

  function review(latest: ViewDto, nextLayout: ViewDto["layout"], nextFields: string[]) {
    setView(latest);
    setVisibleFieldIds(nextFields);
    setTitle(patch.title ?? latest.title);
    setLayout(nextLayout);
    setSort(patch.sort ?? latest.sort);
    setSwimlane(patch.boardSwimlane ?? latest.boardSwimlane);
    setTableGrouping(patch.tableGrouping ?? latest.tableGrouping);
    const columns = reviewColumns(view, latest, patch.tableColumns);
    setTableColumns(columns.order);
    setError(columns.error);
    setFilter(patch.filter ?? latest.filter);
    setColumnField(
      patch.boardColumnFieldId === undefined ? latest.boardColumnFieldId : patch.boardColumnFieldId
    );
    setState("review");
  }

  async function restoreDraft(data: Awaited<ReturnType<Props["refresh"]>>, signal: AbortSignal) {
    if (signal.aborted) return;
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
    const nextLayout = patch.layout ?? latest.layout;
    if (!patch.visibleFieldIds || nextLayout === "roadmap")
      return review(latest, nextLayout, latest.visibleFieldIds);
    const current = await readProjectFields(latest.projectId, signal);
    if (signal.aborted) return;
    setChoices({ view: latest, data: current });
    review(latest, nextLayout, reviewFields(view, latest, patch.visibleFieldIds, current));
  }

  async function reload() {
    if (pending.current) return;
    const request = new AbortController();
    pending.current = request;
    setState("refreshing");
    setError("");
    try {
      const data = await refresh();
      await restoreDraft(data, request.signal);
    } catch (error) {
      if (request.signal.aborted) return;
      if (unauthorized(error)) return expire();
      setError("Couldn’t refresh the views. Try again.");
      setState("stale");
    } finally {
      pending.current = null;
    }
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

  function duplicate() {
    if (!view || changed) return;
    return mutate(async (signal) => (await duplicateView(view, signal)).id);
  }

  function move(direction: "earlier" | "later") {
    if (!view || changed) return;
    return mutate(async (signal) => {
      await moveViewTab(project.revision, view, direction, signal);
      return view.id;
    });
  }

  function offered<Value extends string>(
    options: readonly (readonly [Value, string])[],
    current: Value
  ) {
    return options.filter(([value]) => value !== "assignee" || value === current || shared);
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
    swimlanes: offered(swimlanes, boardSwimlane),
    rowGroupings: offered(rowGroupings, tableGrouping),
    columnField,
    setColumnField,
    tableGrouping,
    setTableGrouping,
    tableColumns,
    setTableColumns,
    sort,
    setSort,
    fields: choices?.view === view ? choices?.data : undefined,
    visibleFieldIds,
    toggleField: (id: string) =>
      setVisibleFieldIds((ids) =>
        ids.includes(id) ? ids.filter((item) => item !== id) : [...ids, id].sort()
      ),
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
    duplicate,
    move,
  };
}

type Editor = ReturnType<typeof useViewEditor>;

export function ViewEditor(props: Props) {
  const editor = useViewEditor(props);
  const {
    canDelete,
    canMoveEarlier,
    canMoveLater,
    close,
    writeAccess: { availability },
  } = props;
  return (
    <Modal
      title={editor.view ? "Edit View" : "New View"}
      variant="small-dialog"
      close={() => !editor.busy && close()}
    >
      <ConnectionStatus availability={availability} />
      {editor.confirm ? (
        <DeleteConfirmation editor={editor} disabled={!canDelete || Boolean(availability)} />
      ) : (
        <ViewForm
          editor={editor}
          canDelete={canDelete}
          canMoveEarlier={canMoveEarlier}
          canMoveLater={canMoveLater}
          close={close}
          availability={availability}
        />
      )}
    </Modal>
  );
}

function DeleteConfirmation({ editor, disabled }: { editor: Editor; disabled: boolean }) {
  const { view, setConfirm, busy, remove } = editor;
  return (
    <div className="dialog-form">
      <p>Delete “{view?.title}” from this project?</p>
      <div className="form-actions">
        <button type="button" className="control" onClick={() => setConfirm(false)} disabled={busy}>
          Cancel
        </button>
        <button type="button" className="primary" onClick={remove} disabled={busy || disabled}>
          {busy ? "Deleting…" : "Delete View"}
        </button>
      </div>
    </div>
  );
}

function ViewForm({
  editor,
  canDelete,
  canMoveEarlier,
  canMoveLater,
  close,
  availability,
}: {
  editor: Editor;
  canDelete: boolean;
  canMoveEarlier: boolean;
  canMoveLater: boolean;
  close: () => void;
  availability?: PlanningWriteAccess["availability"];
}) {
  const {
    view,
    title,
    setTitle,
    layout,
    setLayout,
    showBoardSettings,
    sort,
    setSort,
    filter,
    setFilter,
    state,
    setConfirm,
    error,
    notice,
    busy,
    editable,
    changed,
    reload,
    save,
  } = editor;
  const saveLabel = view ? "Save Changes" : "Create View";
  return (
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
      {showBoardSettings && <BoardSettings editor={editor} />}
      {view && layout === "table" && (
        <label>
          Default Row Grouping
          <select
            value={editor.tableGrouping}
            disabled={!editable}
            onChange={(event) => {
              editor.setTableGrouping(editor.rowGroupings[event.currentTarget.selectedIndex][0]);
            }}
          >
            {editor.rowGroupings.map(([value, name]) => (
              <option key={value} value={value}>
                {name}
              </option>
            ))}
          </select>
        </label>
      )}
      <ViewFields editor={editor} />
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
        {view && editable && (
          <>
            <button type="button" className="control" onClick={editor.duplicate} disabled={changed}>
              Duplicate View
            </button>
            <button
              type="button"
              className="control"
              onClick={() => editor.move("earlier")}
              disabled={changed || !canMoveEarlier}
            >
              Move Earlier
            </button>
            <button
              type="button"
              className="control"
              onClick={() => editor.move("later")}
              disabled={changed || !canMoveLater}
            >
              Move Later
            </button>
          </>
        )}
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
            disabled={Boolean(availability)}
          >
            Refresh
          </button>
        )}
        {(editable || state === "saving" || availability) && (
          <button type="submit" className="primary" disabled={!editable || !changed}>
            {busy ? "Saving…" : saveLabel}
          </button>
        )}
      </div>
    </form>
  );
}

function BoardSettings({ editor }: { editor: Editor }) {
  const { fields, columnField, setColumnField, boardSwimlane, setSwimlane, swimlanes, editable } =
    editor;
  return (
    <>
      <BoardColumnField
        fields={Array.isArray(fields) ? fields : undefined}
        value={columnField}
        change={setColumnField}
        disabled={!editable}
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
}

function ViewFields({ editor }: { editor: Editor }) {
  const { view, layout, fields, visibleFieldIds, toggleField, editable } = editor;
  if (!view || layout === "roadmap") return null;
  const props = { fields, selected: visibleFieldIds, toggle: toggleField, disabled: !editable };
  return layout === "table" ? (
    <TableColumnSettings {...props} order={editor.tableColumns} change={editor.setTableColumns} />
  ) : (
    <VisibleFields {...props} />
  );
}

function VisibleFields({
  fields,
  selected,
  toggle,
  disabled,
}: {
  fields: Editor["fields"];
  selected: string[];
  toggle: (id: string) => void;
  disabled: boolean;
}) {
  return (
    <fieldset className="view-field-settings" disabled={disabled}>
      <legend>Visible Fields</legend>
      {Array.isArray(fields) && fields.length > 0 ? (
        <div className="view-field-choices">
          {fields.map(({ id, title }) => (
            <label key={id}>
              <input type="checkbox" checked={selected.includes(id)} onChange={() => toggle(id)} />
              {title}
            </label>
          ))}
        </div>
      ) : (
        <p aria-live="polite">
          {fields === "failed"
            ? "Couldn’t load project fields."
            : fields
              ? "No Custom Fields"
              : "Loading fields…"}
        </p>
      )}
    </fieldset>
  );
}
