import { type Status, statuses } from "@web/workspace/model";
import { type DragHandlers, type DragPosition, usePointerDrag } from "@web/workspace/pointer-drag";
import { ChevronLeft, ChevronRight, GripVertical, Plus } from "lucide-react";
import { type ReactNode, useLayoutEffect, useRef, useState } from "react";

type Card = { id: string; title: string; status: Status };
export type Placement = { before?: string };
type Target = Placement & { status: Status };
type Preview = { item: Card; point: DragPosition; target?: Target };

type Props<T extends Card> = {
  items: T[];
  label?: (status: Status) => string;
  addLabel?: string;
  sorted?: boolean;
  busy?: boolean;
  limit?: number;
  canAdd?: (status: Status) => boolean;
  canMove?: (item: T, status: Status) => boolean;
  add?: (status: Status) => void;
  move?: (item: T, status: Status, place: Placement) => void | Promise<void>;
  card: (item: T, drag: DragHandlers) => ReactNode;
};

function targetAt(
  board: HTMLElement | null,
  item: Card,
  { x, y }: DragPosition,
  sorted: boolean
): Target | undefined {
  const element = document.elementFromPoint(x, y);
  const column = element?.closest<HTMLElement>("[data-board-column]");
  if (!column || !board?.contains(column)) return;
  const status = statuses.find((entry) => entry === column.dataset.boardColumn);
  if (!status || (sorted && status === item.status)) return;
  const cards = column.querySelectorAll<HTMLElement>("[data-board-card]");
  const before = sorted
    ? undefined
    : Array.from(cards).find((card) => {
        if (card.dataset.boardCard === item.id) return false;
        const rect = card.getBoundingClientRect();
        return y < rect.top + rect.height / 2;
      })?.dataset.boardCard;
  return { status, before };
}

function keyboardTarget(
  key: string,
  item: Card,
  items: Card[],
  sorted: boolean
): Target | undefined {
  if (key === "ArrowLeft" || key === "ArrowRight") {
    const status = statuses[statuses.indexOf(item.status) + (key === "ArrowLeft" ? -1 : 1)];
    return status ? { status } : undefined;
  }
  if (sorted || (key !== "ArrowUp" && key !== "ArrowDown")) return;
  const list = items.filter((entry) => entry.status === item.status);
  const index = list.findIndex((entry) => entry.id === item.id);
  if (key === "ArrowUp" && index > 0) return { status: item.status, before: list[index - 1].id };
  if (key === "ArrowDown" && index < list.length - 1)
    return { status: item.status, before: list[index + 2]?.id };
}

export function Board<T extends Card>({
  items,
  label,
  addLabel,
  sorted = false,
  busy = false,
  limit,
  canAdd,
  canMove,
  add,
  move,
  card,
}: Props<T>) {
  const board = useRef<HTMLDivElement>(null);
  const [preview, setPreview] = useState<Preview>();
  const [moveMenu, setMoveMenu] = useState<string>();
  const lastShift = useRef(0);
  const focusRequest = useRef<AbortController | null>(null);
  const [returnFocus, setReturnFocus] = useState<{
    id: string;
    status: Status;
    request: AbortController;
  }>();

  useLayoutEffect(() => () => focusRequest.current?.abort(), []);
  useLayoutEffect(() => {
    if (busy || !returnFocus || returnFocus.request.signal.aborted) return;
    returnFocus.request.abort();
    const column = `[data-board-column="${CSS.escape(returnFocus.status)}"]`;
    const grip = `[data-board-grip="${CSS.escape(returnFocus.id)}"]`;
    board.current?.querySelector<HTMLButtonElement>(`${column} ${grip}`)?.focus();
  }, [busy, returnFocus]);

  function dropTarget(item: T, point: DragPosition) {
    if (!move || busy) return;
    const target = targetAt(board.current, item, point, sorted);
    if (target && canMove?.(item, target.status) !== false) return target;
  }

  const drag = usePointerDrag<T>({
    preview(item, point) {
      const scroller = board.current;
      if (scroller && scroller.scrollWidth > scroller.clientWidth) {
        const rect = scroller.getBoundingClientRect();
        const direction = point.x > rect.right - 25 ? 1 : point.x < rect.left + 25 ? -1 : 0;
        if (direction && Date.now() - lastShift.current > 450) {
          lastShift.current = Date.now();
          scroller.scrollBy({ left: direction * scroller.clientWidth });
        }
      }
      setPreview({ item, point, target: dropTarget(item, point) });
    },
    drop(item, point) {
      const target = dropTarget(item, point);
      if (target) void move?.(item, target.status, { before: target.before });
    },
    clear: () => setPreview(undefined),
  });

  function dragHandlers(item: T, allowTouch = true) {
    if (!move) return {};
    const handlers = drag(item, allowTouch);
    return busy ? { ...handlers, onPointerDown: undefined } : handlers;
  }

  function scroll(direction: number) {
    const scroller = board.current;
    if (scroller) scroller.scrollBy({ left: direction * scroller.clientWidth });
  }

  async function applyMove(item: T, target: Target) {
    if (!move || busy) return;
    focusRequest.current?.abort();
    const origin = document.activeElement;
    const ownsFocus =
      origin?.closest("[data-board-card]")?.getAttribute("data-board-card") === item.id;
    const request = ownsFocus ? new AbortController() : null;
    if (request) {
      focusRequest.current = request;
      const options = { signal: request.signal, capture: true };
      document.addEventListener(
        "focusin",
        (event) => {
          if (event.target !== origin) request.abort();
        },
        options
      );
      document.addEventListener("pointerdown", () => request.abort(), options);
      window.addEventListener("blur", () => request.abort(), { signal: request.signal });
      document.addEventListener(
        "keydown",
        (event) => {
          if (event.key === "Tab") request.abort();
        },
        options
      );
    }
    setMoveMenu(undefined);
    try {
      await move(item, target.status, { before: target.before });
      // Wait for React to commit the new lane before looking up the replacement button.
      if (request && !request.signal.aborted)
        setReturnFocus({ id: item.id, status: target.status, request });
    } catch (error) {
      request?.abort();
      throw error;
    }
  }

  return (
    <>
      <div className="board-arrows">
        <button
          type="button"
          className="icon-button"
          aria-label="Previous column"
          onClick={() => scroll(-1)}
        >
          <ChevronLeft size={18} />
        </button>
        <button
          type="button"
          className="icon-button"
          aria-label="Next column"
          onClick={() => scroll(1)}
        >
          <ChevronRight size={18} />
        </button>
      </div>
      <div className="board" ref={board}>
        {statuses.map((status) => {
          const column = items.filter((item) => item.status === status);
          const highlighted = Boolean(move && !busy && preview?.target?.status === status);
          return (
            <section
              key={status}
              className="board-column"
              aria-label={label?.(status) ?? status}
              data-board-column={status}
              data-drop={highlighted}
            >
              <h2>
                {label?.(status) ?? status} <span className="count">{column.length}</span>
              </h2>
              {status === "In Progress" && limit && column.length > limit && (
                <p className="risk wip">Over the work-in-progress limit of {limit}.</p>
              )}
              <div className="board-stack">
                {column.map((item) => (
                  <div
                    key={item.id}
                    data-board-card={item.id}
                    className="board-card"
                    data-moving={Boolean(move && !busy && preview?.item.id === item.id)}
                    data-before={highlighted && preview?.target?.before === item.id}
                  >
                    {card(item, dragHandlers(item, false))}
                    {move && (
                      <button
                        type="button"
                        className="icon-button board-grip"
                        data-board-grip={item.id}
                        aria-label={`Move ${item.title}`}
                        aria-expanded={moveMenu === item.id}
                        aria-disabled={busy || undefined}
                        title="Drag or use arrow keys"
                        {...dragHandlers(item)}
                        onClick={() => {
                          if (!busy) setMoveMenu(moveMenu === item.id ? undefined : item.id);
                        }}
                        onKeyDown={(event) => {
                          if (event.key === "Escape") setMoveMenu(undefined);
                          const target = keyboardTarget(event.key, item, items, sorted);
                          if (!target || canMove?.(item, target.status) === false) return;
                          event.preventDefault();
                          void applyMove(item, target);
                        }}
                      >
                        <GripVertical size={16} />
                      </button>
                    )}
                    {move && !busy && moveMenu === item.id && (
                      <div className="board-move">
                        <label>
                          Move to
                          <select
                            aria-label={`Move ${item.title} to status`}
                            value={status}
                            onChange={(event) =>
                              applyMove(item, {
                                status: statuses[event.currentTarget.selectedIndex],
                              })
                            }
                          >
                            {statuses.map((option) => (
                              <option
                                key={option}
                                value={option}
                                disabled={canMove?.(item, option) === false}
                              >
                                {label?.(option) ?? option}
                              </option>
                            ))}
                          </select>
                        </label>
                        {(["ArrowUp", "ArrowDown"] as const).map((key) => {
                          const target = keyboardTarget(key, item, items, sorted);
                          return (
                            target && (
                              <button
                                type="button"
                                className="control"
                                key={key}
                                onClick={() => applyMove(item, target)}
                              >
                                {key === "ArrowUp" ? "Move Up" : "Move Down"}
                              </button>
                            )
                          );
                        })}
                      </div>
                    )}
                  </div>
                ))}
                {!sorted && highlighted && !preview?.target?.before && (
                  <span className="board-insert" />
                )}
                {add && addLabel && canAdd?.(status) !== false && (
                  <button type="button" className="add-row" onClick={() => add(status)}>
                    <Plus size={14} /> {addLabel}
                  </button>
                )}
              </div>
            </section>
          );
        })}
      </div>
      {move && !busy && preview && (
        <div
          className="drag-preview"
          aria-hidden="true"
          style={{ left: preview.point.x, top: preview.point.y }}
        >
          {preview.item.title}
        </div>
      )}
    </>
  );
}

export function placeCard<T extends Card>(items: T[], moved: T, { before }: Placement) {
  const next = items.filter((item) => item.id !== moved.id);
  const last = next.map((item) => item.status).lastIndexOf(moved.status);
  const index = before
    ? next.findIndex((item) => item.id === before)
    : last < 0
      ? next.length
      : last + 1;
  next.splice(index < 0 ? next.length : index, 0, moved);
  return next;
}
