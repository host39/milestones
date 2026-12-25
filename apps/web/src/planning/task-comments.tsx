import { ApiError } from "@web/api/errors";
import { sessionEnded } from "@web/api/sharing";
import { type CommentScope, listTaskComments, postTaskComment } from "@web/api/task-comments";
import { MentionField, MentionText } from "@web/planning/mentions";
import { Pagination, pageSize } from "@web/planning/pagination";
import { useEffect, useRef, useState } from "react";

const when = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });
type Result = Awaited<ReturnType<typeof listTaskComments>> | "failed" | "unavailable";

export function TaskComments({
  owner,
  project,
  task,
  canPost,
  expire,
}: CommentScope & { canPost: boolean; expire: () => void }) {
  const [query, setQuery] = useState({ offset: 0 });
  const [result, setResult] = useState<Result>();
  const [body, setBody] = useState("");
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  const pending = useRef<AbortController | null>(null);
  const length = Array.from(body.trim()).length;

  useEffect(() => {
    let active: AbortController | undefined;
    function load() {
      if (pending.current) return;
      active?.abort();
      const request = new AbortController();
      active = request;
      setResult(undefined);
      void listTaskComments({ owner, project, task }, pageSize, query.offset, request.signal).then(
        (page) => {
          if (!request.signal.aborted) setResult(page);
        },
        (error: unknown) => {
          if (request.signal.aborted) return;
          if (sessionEnded(error)) expire();
          else
            setResult(error instanceof ApiError && error.status === 404 ? "unavailable" : "failed");
        }
      );
    }
    load();
    window.addEventListener("focus", load);
    return () => {
      active?.abort();
      window.removeEventListener("focus", load);
    };
  }, [expire, owner, project, query, task]);

  useEffect(() => () => pending.current?.abort(), []);

  function postFailed(error: unknown) {
    if (sessionEnded(error)) expire();
    else if (error instanceof ApiError && error.status === 404) setResult("unavailable");
    else {
      setMessage("Couldn’t confirm the comment. Check the thread before trying again.");
      setQuery({ offset: 0 });
    }
  }

  async function submit() {
    if (
      !canPost ||
      pending.current ||
      !length ||
      length > 2000 ||
      !navigator.onLine ||
      document.hidden
    )
      return;
    const request = new AbortController();
    pending.current = request;
    setBusy(true);
    setMessage("");
    try {
      await postTaskComment({ owner, project, task }, body, request.signal);
      if (request.signal.aborted) return;
      setBody("");
      setQuery({ offset: 0 });
    } catch (error) {
      if (!request.signal.aborted) postFailed(error);
    } finally {
      if (!request.signal.aborted) {
        pending.current = null;
        setBusy(false);
      }
    }
  }

  if (!result) return <p role="status">Loading comments…</p>;
  if (result === "unavailable") return <p role="alert">Comments are unavailable.</p>;
  if (result === "failed") {
    return (
      <>
        <p role="alert">Couldn’t load comments.</p>
        <button
          type="button"
          className="control"
          onClick={() => setQuery({ offset: query.offset })}
        >
          Retry
        </button>
      </>
    );
  }
  return (
    <section className="task-thread" aria-label="Task comments">
      {result.omitted > 0 && (
        <p role="status">
          Couldn’t display {result.omitted} {result.omitted === 1 ? "comment" : "comments"} on this
          page.
        </p>
      )}
      {result.items.length ? (
        <ul className="comment-list">
          {result.items.map((item) => (
            <li key={item.id}>
              <header>
                <strong dir="auto">
                  {item.authorId === owner ? "You" : (item.authorName ?? "Former member")}
                </strong>
                <time dateTime={item.createdAt}>{when.format(new Date(item.createdAt))}</time>
              </header>
              <p dir="auto">
                <MentionText text={item.body} project={project} owner={owner} />
              </p>
            </li>
          ))}
        </ul>
      ) : (
        <p>No comments on this page.</p>
      )}
      <Pagination
        offset={query.offset}
        total={result.total}
        select={(offset) => setQuery({ offset })}
        disabled={busy}
      />
      <button
        type="button"
        className="control"
        disabled={busy}
        onClick={() => setQuery({ offset: query.offset })}
      >
        Refresh Comments
      </button>
      {canPost && (
        <form
          className="dialog-form"
          onSubmit={(event) => {
            event.preventDefault();
            void submit();
          }}
        >
          <MentionField
            label="Comment"
            value={body}
            change={setBody}
            rows={3}
            project={project}
            owner={owner}
            disabled={busy}
            required
          />
          <button type="submit" className="primary" disabled={busy || !length || length > 2000}>
            Post Comment
          </button>
          {length > 2000 && <p role="status">Use up to 2,000 characters.</p>}
          {message && <p role="alert">{message}</p>}
        </form>
      )}
    </section>
  );
}
