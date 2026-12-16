import { createViewRequestSchema, type ProjectDto, type ViewDto } from "@milestones/contracts";
import { ApiError } from "@web/api/errors";
import { createView, deleteView, PlanningProjectArchivedError, patchView } from "@web/api/planning";
import { unauthorized, type usePlanning } from "@web/planning/data";
import { ViewLayoutField } from "@web/planning/view-layout";
import { Modal } from "@web/workspace/controls";
import { type FormEvent, useEffect, useRef, useState } from "react";

type Props = {
  project: ProjectDto;
  initial?: ViewDto;
  canDelete: boolean;
  close: () => void;
  saved: (id?: string) => void;
  refresh: ReturnType<typeof usePlanning>["refresh"];
  expire: () => void;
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

function useViewEditor({ project, initial, canDelete, close, saved, refresh, expire }: Props) {
  const [view, setView] = useState(initial);
  const [title, setTitle] = useState(initial?.title ?? "");
  const [layout, setLayout] = useState(initial?.layout ?? "table");
  const [state, setState] = useState<State>("editing");
  const [confirm, setConfirm] = useState(false);
  const [error, setError] = useState("");
  const pending = useRef<AbortController | null>(null);
  useEffect(() => () => pending.current?.abort(), []);

  const busy = state === "saving" || state === "refreshing";
  const editable = !project.archived && ["editing", "review"].includes(state);
  const trimmed = title.trim();
  const patch = {
    ...(trimmed !== view?.title && { title: trimmed }),
    ...(layout !== view?.layout && { layout }),
  };
  const changed = Object.keys(patch).length > 0;
  let notice = "";
  if (state === "review") notice = "Review your changes against the current view before saving.";
  else if (view && changed && editable) notice = "Unsaved changes";

  function failed(error: unknown) {
    if (unauthorized(error)) return expire();
    setConfirm(false);
    if (error instanceof ApiError && error.status === 400) {
      setError("Check the view name and layout.");
      setState("editing");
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
    setState("review");
  }

  async function mutate(operation: (signal: AbortSignal) => Promise<string | undefined>) {
    if (!editable || pending.current) return;
    const request = new AbortController();
    pending.current = request;
    setState("saving");
    setError("");
    try {
      const id = await operation(request.signal);
      if (!request.signal.aborted) saved(id);
    } catch (error) {
      if (!request.signal.aborted) failed(error);
    } finally {
      pending.current = null;
    }
  }

  function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!changed) return;
    const input = createViewRequestSchema.safeParse({ title: trimmed, layout });
    if (!input.success) return setError("Enter a valid view name and layout.");
    return mutate(async (signal) => {
      const result = view
        ? await patchView(view, patch, signal)
        : await createView(project.id, input.data, signal);
      return result.id;
    });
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

  const name = view ? "Edit View" : "New View";
  const saveLabel = view ? "Save Changes" : "Create View";
  return (
    <Modal title={name} variant="small-dialog" close={() => !busy && close()}>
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
              disabled={busy || !canDelete}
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
              <button type="button" className="control" onClick={reload}>
                Refresh
              </button>
            )}
            {(editable || state === "saving") && (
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
