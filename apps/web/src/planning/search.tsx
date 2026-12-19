import type { ListResponse, SearchHitDto, TaskDto } from "@milestones/contracts";
import { ApiError } from "@web/api/errors";
import { getTask, searchPlanning } from "@web/api/planning";
import { type PlanningConnection, unauthorized } from "@web/planning/data";
import { planningProjectUrl } from "@web/planning/view-path";
import { Modal } from "@web/workspace/controls";
import { goalUrl } from "@web/workspace/navigation";
import { Search } from "lucide-react";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { Link } from "react-router-dom";

const limit = 15;
const kinds = { goal: "Goal", project: "Project", task: "Task" };
const errors = { search: "Couldn’t search. Try again.", task: "Couldn’t open this task." };
type Action = keyof typeof errors;
type Results = ListResponse<SearchHitDto> & { term: string; offset: number };

type Props = {
  owner: string;
  getConnection: () => PlanningConnection;
  openTask: (task: TaskDto) => void;
  close: () => void;
  expire: () => void;
};

export function PlanningSearch({
  available,
  open,
  activate,
  ...props
}: Props & { available: boolean; open: boolean; activate: () => void }) {
  return (
    <>
      <button
        type="button"
        className="icon-button"
        aria-label="Search"
        title="Search"
        disabled={!available}
        onClick={activate}
      >
        <Search size={18} aria-hidden />
      </button>
      {open && available && <SearchDialog {...props} />}
    </>
  );
}

function SearchDialog({ owner, getConnection, openTask, close, expire }: Props) {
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
    const connection = getConnection();
    if (connection.phase !== "verified" || active.current) return;
    const request = new AbortController();
    const current = () => !request.signal.aborted && getConnection() === connection;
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
    const status = reason instanceof ApiError ? reason.status : 0;
    if (unauthorized(reason) || status === 412) {
      close();
      expire();
      return;
    }
    setError(
      kind === "search" && status === 400 ? "Enter one to eight words to search." : errors[kind]
    );
  }

  function find(offset = 0) {
    const term = query.trim();
    if (!term || active.current) return;
    setResults(undefined);
    void read(
      "search",
      (signal) => searchPlanning(term, { limit, offset }, owner, signal),
      (result) => setResults({ ...result, term, offset })
    );
  }

  function task(hit: Extract<SearchHitDto, { kind: "task" }>) {
    void read(
      "task",
      (signal) =>
        getTask({ id: hit.id, projectId: hit.projectId, parentTaskId: null }, signal, owner),
      (item) => {
        close();
        openTask(item);
      }
    );
  }

  return (
    <Modal title="Search" variant="palette" close={close}>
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
        {page?.items.map((hit) =>
          hit.kind === "task" ? (
            <button
              key={hit.id}
              type="button"
              disabled={Boolean(pending)}
              onClick={() => task(hit)}
            >
              {hit.title} <small>{kinds[hit.kind]}</small>
            </button>
          ) : (
            <Link
              key={hit.id}
              to={hit.kind === "goal" ? goalUrl(hit.id) : planningProjectUrl(hit.id)}
              onClick={close}
            >
              {hit.title} <small>{kinds[hit.kind]}</small>
            </Link>
          )
        )}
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
