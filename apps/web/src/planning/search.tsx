import type { ListResponse, SearchHitDto } from "@milestones/contracts";
import { planningProjectUrl } from "@web/planning/view-path";
import { Modal } from "@web/workspace/controls";
import { goalUrl } from "@web/workspace/navigation";
import { FolderKanban, Goal, Search, Sparkles, SquareCheck } from "lucide-react";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { Link } from "react-router-dom";

const limit = 15;
const kinds = {
  task: { heading: "Tasks", icon: SquareCheck },
  project: { heading: "Projects", icon: FolderKanban },
  goal: { heading: "Goals", icon: Goal },
} as const;
const errors = { search: "Couldn’t search. Try again.", task: "Couldn’t open this task." };
type Action = keyof typeof errors;
type Results = ListResponse<SearchHitDto> & { term: string; offset: number };

type TaskHit = Extract<SearchHitDto, { kind: "task" }>;

type Props<Task> = {
  find: (
    term: string,
    page: { limit: number; offset: number },
    signal: AbortSignal
  ) => Promise<ListResponse<SearchHitDto>>;
  loadTask: (hit: TaskHit, signal: AbortSignal) => Promise<Task>;
  openTask: (task: Task) => void;
  /** The verified session. An answer that arrives under another one is dropped. */
  session: () => object | undefined;
  failure: (error: unknown) => "ended" | "query" | undefined;
  context: (hit: SearchHitDto) => string | undefined;
  /** Absent while no AI provider is set up. */
  ask?: (prompt: string) => void;
  close: () => void;
  expire: () => void;
};

export function PlanningSearch<Task>({
  find: search,
  loadTask,
  openTask,
  session,
  failure,
  context,
  ask,
  close,
  expire,
}: Props<Task>) {
  const [query, setQuery] = useState("");
  const [results, setResults] = useState<Results>();
  const [pending, setPending] = useState<Action>();
  const [error, setError] = useState("");
  const input = useRef<HTMLInputElement>(null);
  const active = useRef<AbortController>(null);
  const page = results?.term === query.trim() ? results : undefined;

  useEffect(() => input.current?.focus(), []);
  useLayoutEffect(() => () => active.current?.abort(), []);

  async function read<T>(
    kind: Action,
    load: (signal: AbortSignal) => Promise<T>,
    ready: (result: T) => void
  ) {
    const started = session();
    if (!started || active.current) return;
    const request = new AbortController();
    const current = () => !request.signal.aborted && session() === started;
    active.current = request;
    setPending(kind);
    setError("");
    try {
      const result = await load(request.signal);
      if (current()) ready(result);
    } catch (reason) {
      if (current()) showError(kind, reason);
    } finally {
      active.current = null;
      if (!request.signal.aborted) setPending(undefined);
    }
  }

  function showError(kind: Action, reason: unknown) {
    const cause = failure(reason);
    if (cause === "ended") {
      close();
      expire();
      return;
    }
    setError(
      kind === "search" && cause === "query" ? "Enter one to eight words to search." : errors[kind]
    );
  }

  function find(offset = 0) {
    const term = query.trim();
    if (!term || active.current) return;
    setResults(undefined);
    void read(
      "search",
      (signal) => search(term, { limit, offset }, signal),
      (result) => setResults({ ...result, term, offset })
    );
  }

  function task(hit: TaskHit) {
    void read(
      "task",
      (signal) => loadTask(hit, signal),
      (item) => {
        close();
        openTask(item);
      }
    );
  }

  useEffect(() => {
    if (!ask) return;
    function shortcut(event: KeyboardEvent) {
      if (event.key.toLowerCase() !== "j" || !(event.ctrlKey || event.metaKey)) return;
      event.preventDefault();
      ask?.(query.trim());
    }
    window.addEventListener("keydown", shortcut);
    return () => window.removeEventListener("keydown", shortcut);
  }, [ask, query]);

  return (
    <Modal title="Search" variant="palette" close={close}>
      {ask && (
        <fieldset className="segmented palette-tabs">
          <legend className="sr-only">Search or ask</legend>
          <button type="button" aria-pressed="true" onClick={() => input.current?.focus()}>
            <Search size={14} aria-hidden /> Search
          </button>
          <button
            type="button"
            aria-keyshortcuts="Control+J"
            aria-pressed="false"
            onClick={() => ask(query.trim())}
          >
            <Sparkles size={14} aria-hidden /> Ask AI <kbd aria-hidden>Ctrl J</kbd>
          </button>
        </fieldset>
      )}
      <form
        className="palette-input"
        onSubmit={(event) => {
          event.preventDefault();
          find();
        }}
      >
        <input
          type="search"
          ref={input}
          aria-label="Search tasks, projects and goals"
          placeholder="Search tasks, projects and goals"
          maxLength={256}
          value={query}
          onChange={(event) => {
            setQuery(event.currentTarget.value);
            setError("");
          }}
        />
        <button type="submit" className="control" disabled={!query.trim() || Boolean(pending)}>
          Search
        </button>
      </form>
      <div className="palette-results">
        {pending && <p role="status">{pending === "search" ? "Searching…" : "Opening task…"}</p>}
        {error && <p role="alert">{error}</p>}
        {(["task", "project", "goal"] as const).map((kind) => {
          const hits = page?.items.filter((hit) => hit.kind === kind);
          if (!hits?.length) return null;
          return (
            <section key={kind} aria-label={kinds[kind].heading}>
              <h3>{kinds[kind].heading}</h3>
              {hits.map((hit) => (
                <Result
                  key={hit.id}
                  hit={hit}
                  context={context(hit)}
                  disabled={Boolean(pending)}
                  openTask={task}
                  close={close}
                />
              ))}
            </section>
          );
        })}
        {page && !page.items.length && <p className="empty">No results</p>}
        {page && (page.offset > 0 || page.total > limit) && (
          <nav aria-label="Search Results Pages">
            <button
              type="button"
              disabled={page.offset === 0}
              onClick={() => find(page.offset - limit)}
            >
              Previous Results
            </button>
            <button
              type="button"
              disabled={page.offset + limit >= page.total}
              onClick={() => find(page.offset + limit)}
            >
              Next Results
            </button>
          </nav>
        )}
      </div>
    </Modal>
  );
}

function Result({
  hit,
  context,
  disabled,
  openTask,
  close,
}: {
  hit: SearchHitDto;
  context?: string;
  disabled: boolean;
  openTask: (hit: TaskHit) => void;
  close: () => void;
}) {
  const Icon = kinds[hit.kind].icon;
  const content = (
    <>
      <Icon size={16} aria-hidden />
      <span>
        {hit.title} {context && <small>{context}</small>}
      </span>
    </>
  );
  if (hit.kind === "task")
    return (
      <button type="button" disabled={disabled} onClick={() => openTask(hit)}>
        {content}
      </button>
    );
  return (
    <Link to={hit.kind === "goal" ? goalUrl(hit.id) : planningProjectUrl(hit.id)} onClick={close}>
      {content}
    </Link>
  );
}
