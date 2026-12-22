import type { MemberDto } from "@milestones/contracts";
import type { ApiError } from "@web/api/errors";
import { isShared, peopleFilters } from "@web/planning/people";
import { ListFilter } from "lucide-react";
import { type ReactNode, useEffect, useId, useRef, useState } from "react";

type Props = {
  query: string;
  error?: ApiError;
  disabled: boolean;
  apply: (query: string) => void;
  members?: MemberDto[];
  children?: ReactNode;
};

const filterExamples = [
  "status:todo",
  "status:inprogress",
  "status:done",
  "is:open",
  "is:done",
  "priority:low",
  "priority:medium",
  "priority:high",
  "priority:urgent",
  "iteration:@current",
  "iteration:@next",
  "iteration:@previous",
  "start:>=@today",
  "due:<@today",
  "due:<=@today+7d",
  "estimate:>0",
  "has:label",
  "has:goal",
  "has:estimate",
  "has:start",
  "has:due",
  "no:label",
  "no:goal",
  "no:estimate",
  "no:start",
  "no:due",
];

const peopleExamples = ["assignee:@me", "has:assignee", "no:assignee"];

function filterSuggestions(draft: string, members?: MemberDto[]) {
  const token = /(?:^|\s)-?([a-z][\w:@<>=+.-]*)$/i.exec(draft);
  if (!token || (draft.match(/\\.|"/g)?.filter((entry) => entry === '"').length ?? 0) % 2)
    return [];
  const [, suffix] = token;
  const prefix = draft.slice(0, draft.length - suffix.length);
  const examples = isShared(members) ? [...filterExamples, ...peopleExamples] : filterExamples;
  return examples
    .filter((example) => example.startsWith(suffix.toLowerCase()) && example !== suffix)
    .map((example) => prefix + example)
    .slice(0, 6);
}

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

const value = String.raw`\s*(?:"[^"]*"|[^\s",]+)\s*`;
const clause = new RegExp(String.raw`-?[^\s:,"]+:${value}(?:,${value})*`, "g");

/** Shows the tasks of one person by changing the assignee clause of the filter. */
function PersonFilter({
  query,
  members,
  disabled,
  change,
}: {
  query: string;
  members?: MemberDto[];
  disabled: boolean;
  change: (query: string) => void;
}) {
  const options = peopleFilters(members);
  const clauses = (query.match(clause) ?? []).map((text) => text.trim());
  const people = clauses.filter((text) => /^-?(?:assignee:|(?:has|no):assignee$)/i.test(text));
  const current = people.join(" ");
  const known = !current || options.some(([filter]) => filter === current);
  return (
    <select
      className="control"
      aria-label="Assignee"
      value={current}
      disabled={disabled}
      onChange={(event) =>
        change(
          [...clauses.filter((text) => !people.includes(text)), event.currentTarget.value]
            .join(" ")
            .trim()
        )
      }
    >
      <option value="">Everyone</option>
      {options.map(([filter, name]) => (
        <option key={filter} value={filter}>
          {name}
        </option>
      ))}
      {!known && <option value={current}>{current}</option>}
    </select>
  );
}

export function TaskFilter({ query, error, disabled, apply, members, children }: Props) {
  const [draft, setDraft] = useState(query);
  const [lastQuery, setLastQuery] = useState(query);
  const input = useRef<HTMLInputElement>(null);
  const hint = useId();
  const suggestions = useId();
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
            list={suggestions}
            value={draft}
            placeholder='status:"In Progress"'
            aria-invalid={invalid || undefined}
            aria-describedby={invalid ? hint : undefined}
            onChange={(event) => setDraft(event.currentTarget.value)}
          />
        </label>
        <datalist id={suggestions}>
          {filterSuggestions(draft, members).map((value) => (
            <option key={value} value={value} />
          ))}
        </datalist>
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
        {isShared(members) && (
          <PersonFilter
            query={query}
            members={members}
            disabled={disabled}
            change={(next) => {
              setDraft(next);
              apply(next);
            }}
          />
        )}
        {children}
      </form>
      {error && (
        <p id={hint} role="alert">
          {error.message}
        </p>
      )}
    </>
  );
}
