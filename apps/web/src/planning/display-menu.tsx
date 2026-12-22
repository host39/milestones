import { ChevronDown, SlidersHorizontal } from "lucide-react";
import { createContext, type ReactNode, useContext, useEffect, useRef } from "react";
import { createPortal } from "react-dom";

/** Where the open view puts its own controls inside the Display menu. */
export const DisplaySlot = createContext<HTMLElement | null>(null);

export function InDisplay({ children }: { children: ReactNode }) {
  const slot = useContext(DisplaySlot);
  return slot && createPortal(children, slot);
}

export function DisplayMenu({
  slot,
  children,
}: {
  slot: (element: HTMLElement | null) => void;
  children: ReactNode;
}) {
  const menu = useRef<HTMLDetailsElement>(null);
  useEffect(() => {
    function close(event: Event) {
      const details = menu.current;
      if (!details?.open) return;
      if (event instanceof KeyboardEvent) {
        if (event.key !== "Escape") return;
        details.querySelector("summary")?.focus();
      } else if (event.target instanceof Node && details.contains(event.target)) return;
      details.open = false;
    }
    document.addEventListener("pointerdown", close);
    document.addEventListener("keydown", close);
    return () => {
      document.removeEventListener("pointerdown", close);
      document.removeEventListener("keydown", close);
    };
  }, []);
  return (
    <details className="view-options" ref={menu}>
      <summary className="control">
        <SlidersHorizontal size={15} aria-hidden /> Display <ChevronDown size={14} aria-hidden />
      </summary>
      <div className="display-menu">
        <div className="display-slot" ref={slot} />
        {children}
      </div>
    </details>
  );
}
