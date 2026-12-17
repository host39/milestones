import type { ApiError } from "@web/api/errors";
import { ListFilter } from "lucide-react";
import { useEffect, useId, useRef, useState } from "react";

type Props = {
  query: string;
  error?: ApiError;
  disabled: boolean;
  apply: (query: string) => void;
};

function selection(query: string, details: ApiError["details"]) {
  const { start, end } = details ?? {};
  if (
    typeof start !== "number" ||
    typeof end !== "number" ||
    !Number.isInteger(start) ||
    !Number.isInteger(end) ||
    start < 0 ||
    end < start
  )
    return;
  // The server counts Unicode scalar values. Inputs use UTF-16 offsets.
  const chars = Array.from(query);
  if (end > chars.length) return;
  return [chars.slice(0, start).join("").length, chars.slice(0, end).join("").length] as const;
}

export function TaskFilter({ query, error, disabled, apply }: Props) {
  const [draft, setDraft] = useState(query);
  const [lastQuery, setLastQuery] = useState(query);
  const input = useRef<HTMLInputElement>(null);
  const hint = useId();
  if (lastQuery !== query) {
    setLastQuery(query);
    if (draft === lastQuery) setDraft(query);
  }

  useEffect(() => {
    const field = input.current;
    if (!field || !error || field.value !== query) return;
    const range = selection(query, error.details);
    if (range) field.setSelectionRange(...range);
  }, [error, query]);

  const invalid = Boolean(error && draft === query);
  return (
    <>
      <form
        className="filter-row"
        onSubmit={(event) => {
          event.preventDefault();
          const next = draft.trim();
          if (disabled || next === query) return;
          setDraft(next);
          apply(next);
        }}
      >
        <label className="filter-bar">
          <ListFilter size={15} aria-hidden />
          <span className="sr-only">Filter tasks</span>
          <input
            ref={input}
            type="search"
            value={draft}
            placeholder='status:"In Progress"'
            aria-invalid={invalid || undefined}
            aria-describedby={invalid ? hint : undefined}
            onChange={(event) => setDraft(event.currentTarget.value)}
          />
        </label>
        <button type="submit" className="control" disabled={disabled || draft.trim() === query}>
          Apply
        </button>
        <button
          type="button"
          className="control"
          disabled={disabled || (!query && !draft)}
          onClick={() => {
            setDraft("");
            if (query) apply("");
          }}
        >
          Clear
        </button>
      </form>
      {error && (
        <p id={hint} role="alert">
          {error.message}
        </p>
      )}
    </>
  );
}
