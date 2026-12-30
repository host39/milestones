import {
  type ViewDto,
  type WipLaneDto,
  type WipStatusDto,
  wipLimitSize,
} from "@milestones/contracts";
import { ApiError } from "@web/api/errors";
import { ConnectionStatus, type PlanningAvailability } from "@web/planning/connection";
import {
  type BoardColumns,
  missingWipLimits,
  sameWipConfig,
  type usePlanning,
  type WipData,
  wipLaneKey,
} from "@web/planning/data";
import type { BoardLaneLimit } from "@web/workspace/board";
import { Modal } from "@web/workspace/controls";
import { type FormEvent, type ReactNode, useState } from "react";

export type LaneLimit = (lane: WipLaneDto, name: string) => BoardLaneLimit | undefined;

type Props = {
  view: ViewDto;
  board?: BoardColumns;
  wip?: WipData;
  disabled: boolean;
  availability?: PlanningAvailability;
  archived: boolean;
  refresh: ReturnType<typeof usePlanning>["refresh"];
  saveLimits: ReturnType<typeof usePlanning>["saveLimits"];
  children: (limit: LaneLimit) => ReactNode;
};

type Draft = {
  lane: WipLaneDto;
  name: string;
  view: ViewDto;
  snapshot: ReadonlyMap<string, WipStatusDto>;
  maximum: string;
};

const stale = "The Board changed. Reload to review the current column limit.";

function saveFailure(error: unknown) {
  return error instanceof ApiError && ![404, 409, 412, 422].includes(error.status)
    ? "Couldn’t save the column limit. Reload to check the current limit."
    : stale;
}

function limitValue(snapshot: Draft["snapshot"], lane: WipLaneDto) {
  const limit = snapshot.get(wipLaneKey(lane));
  return limit ? String(limit.maxItems) : "";
}

export function BoardLimits({
  view,
  board,
  wip,
  disabled,
  availability,
  archived,
  refresh,
  saveLimits,
  children,
}: Props) {
  const [draft, setDraft] = useState<Draft>();
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState("");
  const [review, setReview] = useState(false);
  const [repairFailure, setRepairFailure] = useState("");
  const missing = missingWipLimits(board, wip);
  const changed =
    draft && (missing.length > 0 || !sameWipConfig(draft.view, draft.snapshot, view, wip));
  const message = failure || (changed ? stale : "");
  const atCapacity = draft?.snapshot.size === 100 && !draft.snapshot.has(wipLaneKey(draft.lane));

  function limit(lane: WipLaneDto, name: string): BoardLaneLimit | undefined {
    if (!wip || wip === "unavailable") return;
    return {
      status: wip.get(wipLaneKey(lane)),
      edit:
        archived || missing.length
          ? undefined
          : () => {
              if (disabled) return;
              setFailure("");
              setReview(false);
              setDraft({ lane, name, view, snapshot: wip, maximum: limitValue(wip, lane) });
            },
    };
  }

  async function remove(optionId: string) {
    if (!board || !wip || wip === "unavailable" || busy || disabled || archived) return;
    setBusy(true);
    setRepairFailure("");
    try {
      const failed = await saveLimits(view, wip, { optionId, fieldRevision: board.fieldRevision });
      if (failed) setRepairFailure(saveFailure(failed.error));
    } finally {
      setBusy(false);
    }
  }

  async function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!draft || busy || disabled || archived || message || atCapacity) return;
    const { lane, snapshot, maximum } = draft;
    const parsed = wipLimitSize.nullable().safeParse(maximum === "" ? null : Number(maximum));
    if (!parsed.success) return;
    const key = wipLaneKey(lane);
    if (parsed.data === (snapshot.get(key)?.maxItems ?? null)) return setDraft(undefined);
    const limits = [...snapshot]
      .filter(([id]) => id !== key)
      .map(([, { lane, maxItems }]) => ({ lane, maxItems }));
    if (parsed.data !== null) limits.push({ lane, maxItems: parsed.data });
    setBusy(true);
    try {
      const failed = await saveLimits(draft.view, snapshot, { limits });
      if (!failed) return setDraft(undefined);
      setFailure(saveFailure(failed.error));
    } finally {
      setBusy(false);
    }
  }

  async function reload() {
    if (!draft || busy || availability) return;
    setBusy(true);
    setReview(false);
    try {
      const next = await refresh();
      if (
        !next?.wip ||
        next.wip === "unavailable" ||
        next.view?.id !== draft.view.id ||
        next.view.boardColumnFieldId !== draft.view.boardColumnFieldId ||
        next.project?.archived ||
        ("id" in draft.lane &&
          (!next.board ||
            next.board === "unsupported" ||
            !next.board.columns.some(({ id }) => id === wipLaneKey(draft.lane))))
      ) {
        return setFailure("Couldn’t reload this column. Check the current Board.");
      }
      setDraft({
        ...draft,
        view: next.view,
        snapshot: next.wip,
        maximum: limitValue(next.wip, draft.lane),
      });
      setFailure("");
      setReview(true);
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      {wip === "unavailable" && (
        <p className="empty" role="status">
          Couldn’t load column limits.
        </p>
      )}
      {missing.length > 0 && (
        <section aria-label="Unavailable Column Limits">
          <p>These limits belong to options that are no longer available.</p>
          <ul>
            {missing.map(({ id, maxItems }) => (
              <li key={id}>
                Option <bdi>{id}</bdi> · Limit {maxItems}
                {!archived && (
                  <button
                    type="button"
                    className="control"
                    disabled={busy || disabled || Boolean(availability)}
                    onClick={() => remove(id)}
                  >
                    Remove Limit
                  </button>
                )}
              </li>
            ))}
          </ul>
          {repairFailure && <p role="alert">{repairFailure}</p>}
        </section>
      )}
      {children(limit)}
      {draft && (
        <Modal title={`Limit for ${draft.name}`} close={() => !busy && setDraft(undefined)}>
          <form className="dialog-form" onSubmit={save}>
            <ConnectionStatus availability={availability} />
            <label>
              Work-in-Progress Limit
              <input
                type="number"
                min="0"
                max="100000"
                step="1"
                value={draft.maximum}
                disabled={busy || disabled || archived || Boolean(message)}
                onChange={(event) => setDraft({ ...draft, maximum: event.currentTarget.value })}
              />
            </label>
            <p>Leave blank to remove the limit.</p>
            {atCapacity && !message && (
              <p role="alert">
                Remove a limit before adding another. This Board already has 100 limits.
              </p>
            )}
            {message && <p role="alert">{message}</p>}
            {review && !message && <p role="status">Review the current limit before saving.</p>}
            <div className="form-actions">
              {message ? (
                <button
                  type="button"
                  className="primary"
                  disabled={busy || Boolean(availability)}
                  onClick={reload}
                >
                  Reload Board
                </button>
              ) : (
                <button
                  type="submit"
                  className="primary"
                  disabled={busy || disabled || archived || atCapacity}
                >
                  Save Limit
                </button>
              )}
              <button
                type="button"
                className="control"
                disabled={busy}
                onClick={() => setDraft(undefined)}
              >
                Cancel
              </button>
            </div>
          </form>
        </Modal>
      )}
    </>
  );
}
