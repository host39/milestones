import { type HTMLAttributes, type PointerEvent, useRef } from "react";

export type DragPosition = { x: number; y: number; dx: number; dy: number };
export type DragHandlers = Pick<
  HTMLAttributes<HTMLElement>,
  | "onPointerDown"
  | "onPointerMove"
  | "onPointerUp"
  | "onPointerCancel"
  | "onLostPointerCapture"
  | "onClickCapture"
  | "onKeyDownCapture"
>;

export function usePointerDrag<T>({
  preview,
  drop,
  clear,
}: {
  preview: (item: T, point: DragPosition) => void;
  drop: (item: T, point: DragPosition) => void;
  clear: () => void;
}) {
  const active = useRef<{
    item: T;
    id: number;
    input: string;
    x: number;
    y: number;
    moved: boolean;
  }>(null);
  const suppressClick = useRef(false);

  function position(event: PointerEvent<HTMLElement>) {
    const drag = active.current;
    if (!drag || drag.id !== event.pointerId) return;
    return {
      drag,
      point: {
        x: event.clientX,
        y: event.clientY,
        dx: event.clientX - drag.x,
        dy: event.clientY - drag.y,
      },
    };
  }

  function finish(preventClick: boolean) {
    suppressClick.current = preventClick;
    active.current = null;
    clear();
  }

  function cancelPointer(event: PointerEvent<HTMLElement>) {
    if (active.current?.id === event.pointerId) finish(true);
  }

  function handlers(item: T, allowTouch = true): DragHandlers {
    return {
      onPointerDown(event) {
        if (event.button !== 0 || !event.isPrimary || event.currentTarget.ariaDisabled === "true")
          return;
        suppressClick.current = false;
        if (!allowTouch && event.pointerType === "touch") return;
        active.current = {
          item,
          id: event.pointerId,
          input: event.pointerType,
          x: event.clientX,
          y: event.clientY,
          moved: false,
        };
        event.currentTarget.setPointerCapture(event.pointerId);
      },
      onPointerMove(event) {
        const sample = position(event);
        if (!sample) return;
        const { drag, point } = sample;
        drag.moved ||= Math.hypot(point.dx, point.dy) >= 5;
        if (drag.moved) preview(drag.item, point);
      },
      onPointerUp(event) {
        const sample = position(event);
        if (!sample) return;
        finish(sample.drag.moved);
        if (sample.drag.moved) drop(sample.drag.item, sample.point);
      },
      onPointerCancel: cancelPointer,
      onLostPointerCapture: cancelPointer,
      onKeyDownCapture(event) {
        if (event.key === "Escape" && active.current) finish(true);
      },
      onClickCapture(event) {
        if (event.detail && suppressClick.current) {
          event.preventDefault();
          event.stopPropagation();
          suppressClick.current = false;
        }
      },
    };
  }

  return {
    handlers,
    cancel(input?: string) {
      if (active.current && (input === undefined || active.current.input === input)) finish(true);
    },
  };
}
