import { type RefObject, useEffectEvent, useLayoutEffect } from "react";

type Zoom = { direction: -1 | 1; midpoint: number };

function span(first: Touch, second: Touch) {
  return Math.hypot(first.clientX - second.clientX, first.clientY - second.clientY);
}

function contains(region: HTMLElement, touch: Touch) {
  return touch.target instanceof Node && region.contains(touch.target);
}

function zoomStep(initial: number, [first, second]: TouchList): Zoom | undefined {
  const delta = span(first, second) - initial;
  if (Math.abs(delta) <= Math.max(16, initial * 0.25)) return;
  return { direction: delta > 0 ? -1 : 1, midpoint: (first.clientX + second.clientX) / 2 };
}

export function useRoadmapTouch(
  roadmap: RefObject<HTMLDivElement | null>,
  scroll: RefObject<HTMLDivElement | null>,
  cancelDrag: () => void,
  zoom: (step: Zoom) => void
) {
  const cancel = useEffectEvent(cancelDrag);
  const changeScale = useEffectEvent(zoom);

  useLayoutEffect(() => {
    const region = roadmap.current;
    const timeline = scroll.current;
    if (!region || !timeline) return;
    const listeners = new AbortController();
    const options = { signal: listeners.signal };
    let pinching = false;
    let initial: number | undefined;
    let step: Zoom | undefined;

    function reset() {
      initial = undefined;
      step = undefined;
      cancel();
    }

    const start = (event: TouchEvent) => {
      const touches = Array.from(event.touches);
      if (touches.length === 1) {
        pinching = false;
        initial = undefined;
        step = undefined;
        return;
      }
      if (!touches.some((touch) => contains(region, touch))) return;
      // A second finger can arrive after the first has already previewed a date edit.
      reset();
      if (pinching || touches.length !== 2 || !touches.every((touch) => contains(timeline, touch)))
        return;
      pinching = true;
      initial = span(touches[0], touches[1]);
    };

    function move(event: TouchEvent) {
      if (!pinching) return;
      if (!event.cancelable) return reset();
      event.preventDefault();
      if (initial === undefined || event.touches.length !== 2) return;
      step = zoomStep(initial, event.touches);
    }

    function end(event: TouchEvent) {
      if (!pinching) return;
      if (event.cancelable) event.preventDefault();
      if (event.type === "touchend" && step) changeScale(step);
      reset();
    }

    document.addEventListener("touchstart", start, { ...options, capture: true, passive: true });
    timeline.addEventListener(
      "touchstart",
      (event) => {
        if (pinching && event.cancelable) event.preventDefault();
      },
      { ...options, passive: false }
    );
    timeline.addEventListener("touchmove", move, { ...options, passive: false });
    timeline.addEventListener("touchend", end, { ...options, passive: false });
    timeline.addEventListener("touchcancel", end, options);
    for (const type of ["touchend", "touchcancel"] as const) {
      document.addEventListener(
        type,
        (event) => {
          if (!event.touches.length) pinching = false;
        },
        { ...options, passive: true }
      );
    }
    document.addEventListener(
      "keydown",
      (event) => {
        if (event.key === "Escape") reset();
      },
      options
    );
    document.addEventListener("visibilitychange", reset, options);
    window.addEventListener("offline", reset, options);
    window.addEventListener("blur", reset, options);
    return () => listeners.abort();
  }, [roadmap, scroll]);
}
