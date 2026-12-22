import { useBoardTouch } from "@web/workspace/board-touch";
import { type Status, statuses } from "@web/workspace/model";
import { type DragHandlers, type DragPosition, usePointerDrag } from "@web/workspace/pointer-drag";
import { ChevronLeft, ChevronRight, GripVertical, Plus, SlidersHorizontal } from "lucide-react";
import { type ReactNode, useLayoutEffect, useRef, useState } from "react";

type Card = { id: string; title: string };
export type Placement = { before?: string };
type Target<Column extends string> = Placement & { column: Column };
type Preview<Column extends string> = { item: Card; point: DragPosition; target?: Target<Column> };

export type BoardLaneLimit = {
  status?: { count: number; maxItems: number; warning: boolean };
  edit?: () => void;
};

/** An item is in every group that `of` names, and counts once in its column. */
type Groups<T> = {
  field: string;
  labels: readonly string[];
  of: (item: T) => readonly string[];
};
type Columns<T, Column extends string> = {
  columns: readonly Column[];
  columnOf: (item: T) => Column;
};

type Props<T extends Card, Column extends string> = {
  items: T[];
  label?: (column: Column) => string;
  addLabel?: string;
  groups?: Groups<T>;
  sorted?: boolean;
  busy?: boolean;
  limit?: number;
  laneLimit?: (column: Column, name: string) => BoardLaneLimit | undefined;
  canAdd?: (column: Column) => boolean;
  canMove?: (item: T, column: Column) => boolean;
  add?: (column: Column) => void;
  move?: (item: T, column: Column, place: Placement) => void | Promise<void>;
  card: (item: T, drag: DragHandlers) => ReactNode;
};

function targetAt<Column extends string>(
  board: HTMLElement | null,
  item: Card,
  current: Column,
  columns: readonly Column[],
  { x, y }: DragPosition,
  sorted: boolean
): Target<Column> | undefined {
  const element = document.elementFromPoint(x, y);
  const column = element?.closest<HTMLElement>("[data-board-column]");
  if (!column || !board?.contains(column)) return;
  const destination = columns.find((entry) => entry === column.dataset.boardColumn);
  if (destination === undefined || (sorted && destination === current)) return;
  const cards = column.querySelectorAll<HTMLElement>("[data-board-card]");
  const before = sorted
    ? undefined
    : Array.from(cards).find((card) => {
        if (card.dataset.boardCard === item.id) return false;
        const rect = card.getBoundingClientRect();
        return y < rect.top + rect.height / 2;
      })?.dataset.boardCard;
  return { column: destination, before };
}

function keyboardTarget<T extends Card, Column extends string>(
  key: string,
  item: T,
  items: T[],
  columns: readonly Column[],
  columnOf: (item: T) => Column,
  sorted: boolean
): Target<Column> | undefined {
  const current = columnOf(item);
  if (key === "ArrowLeft" || key === "ArrowRight") {
    const column = columns[columns.indexOf(current) + (key === "ArrowLeft" ? -1 : 1)];
    return column === undefined ? undefined : { column };
  }
  if (sorted || (key !== "ArrowUp" && key !== "ArrowDown")) return;
  const list = items.filter((entry) => columnOf(entry) === current);
  const index = list.findIndex((entry) => entry.id === item.id);
  if (key === "ArrowUp" && index > 0) return { column: current, before: list[index - 1].id };
  if (key === "ArrowDown" && index < list.length - 1)
    return { column: current, before: list[index + 2]?.id };
}

export function Board<T extends Card & { status: Status }>(props: Props<T, Status>) {
  return (
    <LaneBoard<T, Status>
      {...props}
      columns={statuses}
      columnOf={(item) => item.status}
      limitColumn="In Progress"
      moveTo="status"
    />
  );
}

export function LaneBoard<T extends Card, Column extends string>({
  items,
  columns,
  columnOf,
  label,
  addLabel,
  groups,
  moveTo = "column",
  sorted = false,
  busy = false,
  limit,
  limitColumn,
  laneLimit,
  canAdd,
  canMove,
  add,
  move,
  card,
}: Props<T, Column> &
  Columns<T, Column> & {
    limitColumn?: Column;
    moveTo?: "status" | "column";
  }) {
  const board = useRef<HTMLDivElement>(null);
  const [preview, setPreview] = useState<Preview<Column>>();
  const [moveMenu, setMoveMenu] = useState<string>();
  const scrollColumns = moveTo === "column" && columns.length > 3;
  const lastShift = useRef(0);
  const focusRequest = useRef<AbortController | null>(null);
  const [returnFocus, setReturnFocus] = useState<{
    id: string;
    column: Column;
    request: AbortController;
  }>();

  useLayoutEffect(() => () => focusRequest.current?.abort(), []);
  useLayoutEffect(() => {
    if (busy || !returnFocus || returnFocus.request.signal.aborted) return;
    returnFocus.request.abort();
    const column = `[data-board-column="${CSS.escape(returnFocus.column)}"]`;
    const grip = `[data-board-grip="${CSS.escape(returnFocus.id)}"]`;
    board.current?.querySelector<HTMLButtonElement>(`${column} ${grip}`)?.focus();
  }, [busy, returnFocus]);

  function dropTarget(item: T, point: DragPosition) {
    if (!move || busy) return;
    const target = targetAt(board.current, item, columnOf(item), columns, point, sorted);
    if (target && canMove?.(item, target.column) !== false) return target;
  }

  useBoardTouch(board, Boolean(move && !busy && !groups), {
    begin: (id) => items.find((item) => item.id === id && movable(item)),
    preview(item, point) {
      setMoveMenu(undefined);
      setPreview({ item, point, target: dropTarget(item, point) });
    },
    drop(item, point) {
      if (!items.includes(item)) return;
      const target = dropTarget(item, point);
      if (!target) return;
      const column = columnOf(item);
      if (target.column === column) {
        const index = items.indexOf(item);
        const next = items.slice(index + 1).find((entry) => columnOf(entry) === column);
        if (next?.id === target.before) return;
      }
      void move?.(item, target.column, { before: target.before });
    },
    clear: () => setPreview(undefined),
  });

  const { handlers: drag } = usePointerDrag<T>({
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
      if (target) void move?.(item, target.column, { before: target.before });
    },
    clear: () => setPreview(undefined),
  });

  function movable(item: T) {
    return Boolean(move && columns.some((column) => canMove?.(item, column) !== false));
  }

  function dragHandlers(item: T, allowTouch = true) {
    if (!movable(item)) return {};
    const handlers = drag(item, allowTouch);
    return busy ? { ...handlers, onPointerDown: undefined } : handlers;
  }

  function scroll(direction: number) {
    const scroller = board.current;
    if (scroller) scroller.scrollBy({ left: direction * scroller.clientWidth });
  }

  async function applyMove(item: T, target: Target<Column>) {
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
      await move(item, target.column, { before: target.before });
      // Wait for React to commit the new lane before looking up the replacement button.
      if (request && !request.signal.aborted)
        setReturnFocus({ id: item.id, column: target.column, request });
    } catch (error) {
      request?.abort();
      throw error;
    }
  }

  if (groups) {
    return (
      <>
        <BoardArrows visible={scrollColumns} scroll={scroll} />
        <div className="swimlane-scroll" ref={board}>
          <SwimlaneBoard
            groups={groups}
            items={items}
            columns={columns}
            columnOf={columnOf}
            label={label}
            laneLimit={laneLimit}
            busy={busy}
            card={card}
          />
        </div>
      </>
    );
  }

  return (
    <>
      <BoardArrows visible={scrollColumns} scroll={scroll} />
      <div className="board" ref={board} data-scroll-columns={scrollColumns}>
        {columns.map((columnId) => {
          const column = items.filter((item) => columnOf(item) === columnId);
          const name = label?.(columnId) ?? columnId;
          const highlighted = Boolean(move && !busy && preview?.target?.column === columnId);
          return (
            <section
              key={columnId}
              className="board-column"
              aria-label={name}
              data-board-column={columnId}
              data-drop={highlighted}
            >
              <LaneHeading
                name={name}
                count={column.length}
                limit={laneLimit?.(columnId, name)}
                busy={busy}
              />
              {columnId === limitColumn && limit && column.length > limit && (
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
                    {movable(item) && (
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
                          const target = keyboardTarget(
                            event.key,
                            item,
                            items,
                            columns,
                            columnOf,
                            sorted
                          );
                          if (!target || canMove?.(item, target.column) === false) return;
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
                            aria-label={`Move ${item.title} to ${moveTo}`}
                            value={columnId}
                            onChange={(event) =>
                              applyMove(item, {
                                column: columns[event.currentTarget.selectedIndex],
                              })
                            }
                          >
                            {columns.map((option) => (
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
                          const target = keyboardTarget(
                            key,
                            item,
                            items,
                            columns,
                            columnOf,
                            sorted
                          );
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
                {add && addLabel && canAdd?.(columnId) !== false && (
                  <button type="button" className="add-row" onClick={() => add(columnId)}>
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

export function placeCard<T extends Card & { status: Status }>(
  items: T[],
  moved: T,
  { before }: Placement
) {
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

function BoardArrows({
  visible,
  scroll,
}: {
  visible: boolean;
  scroll: (direction: number) => void;
}) {
  return (
    <div className="board-arrows" data-scroll-columns={visible}>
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
  );
}

function LaneHeading({
  name,
  count,
  limit,
  busy,
  table,
}: {
  name: string;
  count: number;
  limit?: BoardLaneLimit;
  busy?: boolean;
  table?: boolean;
}) {
  const Heading = table ? "div" : "h2";
  const capped = limit?.status;
  const title = (
    <Heading className="lane-title">
      {name}{" "}
      <span className="count">{capped ? `${capped.count} / ${capped.maxItems}` : count}</span>
    </Heading>
  );
  return (
    <>
      {limit?.edit ? (
        <div className="board-lane-heading">
          {title}
          <button
            type="button"
            className="icon-button"
            aria-label={`Edit Limit for ${name}`}
            disabled={busy}
            onClick={limit.edit}
          >
            <SlidersHorizontal size={15} aria-hidden />
          </button>
        </div>
      ) : (
        title
      )}
      {capped?.warning && (
        <p className="risk wip">Over the work-in-progress limit of {capped.maxItems}.</p>
      )}
    </>
  );
}

function SwimlaneBoard<T extends Card, Column extends string>({
  groups,
  items,
  columns,
  columnOf,
  label,
  laneLimit,
  busy,
  card,
}: Pick<Props<T, Column>, "items" | "label" | "laneLimit" | "busy" | "card"> &
  Columns<T, Column> & { groups: Groups<T> }) {
  const rows = new Map(groups.labels.map((name) => [name, new Map<Column, T[]>()]));
  const counts = new Map<Column, number>();
  for (const item of items) {
    const column = columnOf(item);
    for (const name of groups.of(item)) {
      const row = rows.get(name);
      const cards = row?.get(column);
      if (cards) cards.push(item);
      else row?.set(column, [item]);
    }
    counts.set(column, (counts.get(column) ?? 0) + 1);
  }

  return (
    <table
      className="swimlane-board"
      aria-label={`Board by ${groups.field}`}
      style={{ minWidth: `${columns.length * 12 + 6}rem` }}
    >
      <thead>
        <tr>
          <th scope="col">{groups.field}</th>
          {columns.map((column) => {
            const name = label?.(column) ?? column;
            return (
              <th scope="col" key={column} aria-label={name}>
                <LaneHeading
                  name={name}
                  count={counts.get(column) ?? 0}
                  limit={laneLimit?.(column, name)}
                  busy={busy}
                  table
                />
              </th>
            );
          })}
        </tr>
      </thead>
      <tbody>
        {[...rows].map(([name, row]) => (
          <tr key={name}>
            <th scope="row">{name}</th>
            {columns.map((column) => (
              <td key={column}>
                <div className="board-stack">
                  {row.get(column)?.map((item) => (
                    <div key={item.id} className="board-card" data-board-card={item.id}>
                      {card(item, {})}
                    </div>
                  ))}
                </div>
              </td>
            ))}
          </tr>
        ))}
      </tbody>
    </table>
  );
}
