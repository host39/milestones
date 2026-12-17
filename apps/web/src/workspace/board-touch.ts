import type { DragPosition } from "@web/workspace/pointer-drag";
import { type RefObject, useEffectEvent, useLayoutEffect } from "react";

type Gesture<T> = {
  id: number;
  item: T;
  point: DragPosition;
  armed: boolean;
  moved: boolean;
};

const hold = 400;
const slop = 8;
const edge = 28;
const dwell = 500;

function laneEdge({ x, y }: DragPosition, { left, right, top, bottom }: DOMRect) {
  if (x < left || x > right || y < top || y > bottom) return 0;
  if (x > right - edge) return 1;
  return x < left + edge ? -1 : 0;
}

function scrollPage({ x, y }: DragPosition, { left, right, top, bottom }: DOMRect) {
  if (x < left || x > right) return;
  if (y >= 0 && y < edge && top < 0) window.scrollBy(0, -22);
  if (y <= innerHeight && y > innerHeight - edge && bottom > innerHeight) window.scrollBy(0, 22);
}

function cardId(target: EventTarget | null) {
  if (
    !(target instanceof Element) ||
    target.closest(".board-grip, .board-move, [data-no-card-drag]")
  )
    return;
  return target.closest<HTMLElement>("[data-board-card]")?.dataset.boardCard;
}

export function useBoardTouch<T>(
  board: RefObject<HTMLDivElement | null>,
  enabled: boolean,
  actions: {
    begin: (id: string) => T | undefined;
    preview: (item: T, point: DragPosition) => void;
    drop: (item: T, point: DragPosition) => void;
    clear: () => void;
  }
) {
  const begin = useEffectEvent(actions.begin);
  const preview = useEffectEvent(actions.preview);
  const drop = useEffectEvent(actions.drop);
  const clear = useEffectEvent(actions.clear);

  useLayoutEffect(() => {
    const scroller = board.current;
    if (!scroller || !enabled) return;
    const listeners = new AbortController();
    const options = { signal: listeners.signal };
    let gesture: Gesture<T> | undefined;
    let consumed: number | undefined;
    let timer: number | undefined;
    let tracking: number | undefined;
    let direction = 0;
    let shiftAt = 0;

    function cancel() {
      window.clearTimeout(timer);
      window.clearInterval(tracking);
      direction = 0;
      if (gesture?.armed) clear();
      gesture = undefined;
    }

    const track = () => {
      if (!gesture?.moved) return;
      const { item, point } = gesture;
      const bounds = scroller.getBoundingClientRect();
      const next = laneEdge(point, bounds);
      const now = performance.now();
      if (next !== direction) {
        direction = next;
        shiftAt = now + dwell;
      }
      const oldLeft = scroller.scrollLeft;
      const oldTop = window.scrollY;
      if (direction && now >= shiftAt) {
        scroller.scrollBy({ left: direction * scroller.clientWidth, behavior: "instant" });
        shiftAt = now + dwell;
      }
      scrollPage(point, bounds);
      if (scroller.scrollLeft !== oldLeft || window.scrollY !== oldTop) preview(item, point);
    };

    function start(event: TouchEvent) {
      if (event.touches.length !== 1) return;
      cancel();
      consumed = undefined;
      if (!navigator.onLine || document.hidden || !matchMedia("(max-width: 840px)").matches) return;
      const id = cardId(event.target);
      if (!id) return;
      const item = begin(id);
      if (!item) return;
      const touch = event.touches[0];
      gesture = {
        id: touch.identifier,
        item,
        point: { x: touch.clientX, y: touch.clientY, dx: 0, dy: 0 },
        armed: false,
        moved: false,
      };
      timer = window.setTimeout(() => {
        if (!gesture) return;
        gesture.armed = true;
        consumed = gesture.id;
        preview(gesture.item, gesture.point);
        tracking = window.setInterval(track, 50);
      }, hold);
    }

    function move(event: TouchEvent) {
      if (!event.cancelable) return cancel();
      // A regular swipe keeps native scrolling until a hold consumes the contact.
      if (consumed !== undefined) event.preventDefault();
      if (!gesture) return;
      const touch = event.touches[0];
      const { point } = gesture;
      const dx = touch.clientX - (point.x - point.dx);
      const dy = touch.clientY - (point.y - point.dy);
      gesture.moved ||= Math.hypot(dx, dy) >= slop;
      gesture.point = { x: touch.clientX, y: touch.clientY, dx, dy };
      if (gesture.armed) return preview(gesture.item, gesture.point);
      if (gesture.moved) cancel();
    }

    function end(event: TouchEvent) {
      const touch = Array.from(event.changedTouches).find(
        ({ identifier }) => identifier === (consumed ?? gesture?.id)
      );
      if (!touch) return;
      if (consumed !== undefined && event.cancelable) event.preventDefault();
      const current = gesture;
      consumed = undefined;
      cancel();
      if (event.type === "touchend" && current?.moved && navigator.onLine && !document.hidden)
        drop(current.item, { ...current.point, x: touch.clientX, y: touch.clientY });
    }

    scroller.addEventListener("touchstart", start, { ...options, passive: true });
    scroller.addEventListener("touchmove", move, { ...options, passive: false });
    scroller.addEventListener("touchend", end, { ...options, passive: false });
    scroller.addEventListener("touchcancel", end, options);
    scroller.addEventListener(
      "contextmenu",
      (event) => {
        if (event.pointerType !== "mouse" && (gesture || consumed !== undefined))
          event.preventDefault();
      },
      options
    );
    document.addEventListener(
      "touchstart",
      (event) => {
        if (event.touches.length > 1) cancel();
      },
      { ...options, capture: true, passive: true }
    );
    document.addEventListener(
      "keydown",
      (event) => {
        if (event.key === "Escape") cancel();
      },
      options
    );
    document.addEventListener("visibilitychange", cancel, options);
    window.addEventListener("offline", cancel, options);
    window.addEventListener("blur", cancel, options);
    return () => {
      listeners.abort();
      cancel();
    };
  }, [board, enabled]);
}
