import { ApiError } from "@web/api/errors";
import { sessionEnded } from "@web/api/sharing";
import {
  type CommentScope,
  deleteTaskComment,
  listTaskComments,
  postTaskComment,
} from "@web/api/task-comments";
import { MentionField, MentionText } from "@web/planning/mentions";
import { Pagination, pageSize } from "@web/planning/pagination";
import { useEffect, useRef, useState } from "react";

const when = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });
type Result = Awaited<ReturnType<typeof listTaskComments>> | "failed";

/** Only text typed by this account in the open task. Never load a comment from a lost thread. */
export function UnpostedComment({ body }: { body: string }) {
  const field = useRef<HTMLTextAreaElement>(null);
  return (
    <div className="dialog-form">
      <p role="alert">Couldn’t confirm the comment. Copy your text before closing this task.</p>
      <label>
        Unsaved comment
        <textarea readOnly ref={field} rows={4} value={body} dir="auto" />
      </label>
      <button
        className="control"
        type="button"
        onClick={() => {
          field.current?.focus();
          field.current?.select();
        }}
      >
        Select Comment Text
      </button>
    </div>
  );
}

export function TaskComments({
  owner,
  owns,
  project,
  task,
  canPost,
  body,
  setBody,
  unavailable,
  expire,
}: CommentScope & {
  owns: boolean;
  canPost: boolean;
  body: string;
  setBody: (body: string) => void;
  unavailable: () => void;
  expire: () => void;
}) {
  const [query, setQuery] = useState({ offset: 0 });
  const [result, setResult] = useState<Result>();
  const [confirm, setConfirm] = useState<string>();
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
      setConfirm(undefined);
      void listTaskComments({ owner, project, task }, pageSize, query.offset, request.signal).then(
        (page) => {
          if (!request.signal.aborted) setResult(page);
        },
        (error: unknown) => {
          if (request.signal.aborted) return;
          if (sessionEnded(error)) expire();
          else if (error instanceof ApiError && error.status === 404) unavailable();
          else setResult("failed");
        }
      );
    }
    load();
    window.addEventListener("focus", load);
    return () => {
      active?.abort();
      window.removeEventListener("focus", load);
    };
  }, [expire, owner, project, query, task, unavailable]);

  useEffect(() => () => pending.current?.abort(), []);

  function writeFailed(error: unknown, deleting: boolean) {
    if (sessionEnded(error)) expire();
    else if (error instanceof ApiError && error.status === 404) {
      if (deleting) setQuery({ offset: 0 });
      else unavailable();
    } else {
      setMessage(
        deleting
          ? "Couldn’t confirm deletion. Check the thread before trying again."
          : "Couldn’t confirm the comment. Check the thread before trying again."
      );
      setQuery({ offset: 0 });
    }
  }

  async function submit(deleting?: string) {
    if (
      !canPost ||
      pending.current ||
      (!deleting && (!length || length > 2000)) ||
      !navigator.onLine ||
      document.hidden
    )
      return;
    const request = new AbortController();
    pending.current = request;
    setBusy(true);
    setMessage("");
    try {
      const scope = { owner, project, task };
      if (deleting) await deleteTaskComment(scope, deleting, request.signal);
      else await postTaskComment(scope, body, request.signal);
      if (request.signal.aborted) return;
      if (!deleting) setBody("");
      setQuery({ offset: 0 });
    } catch (error) {
      if (!request.signal.aborted) writeFailed(error, Boolean(deleting));
    } finally {
      if (!request.signal.aborted) {
        pending.current = null;
        setBusy(false);
      }
    }
  }

  function removal({ id, authorId }: { id: string; authorId: string }) {
    if (!canPost || (!owns && authorId !== owner)) return null;
    if (confirm !== id)
      return (
        <button type="button" className="control" disabled={busy} onClick={() => setConfirm(id)}>
          Delete Comment
        </button>
      );
    return (
      <>
        <button
          type="button"
          className="control"
          disabled={busy}
          onClick={() => setConfirm(undefined)}
        >
          Keep Comment
        </button>
        <button type="button" className="control" disabled={busy} onClick={() => void submit(id)}>
          Confirm Delete
        </button>
      </>
    );
  }

  if (!result) return <p role="status">Loading comments…</p>;
  if (result === "failed") {
    return (
      <>
        <p role="alert">Couldn’t load comments.</p>
        {body && <UnpostedComment body={body} />}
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
      {result.hidden.map((item) => {
        const action = removal(item);
        return (
          action && (
            <div key={item.id}>
              Unreadable comment ({item.id}) {action}
            </div>
          )
        );
      })}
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
              {removal(item)}
            </li>
          ))}
        </ul>
      ) : (
        !result.omitted && <p>No comments on this page.</p>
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
      {!canPost && body && <UnpostedComment body={body} />}
    </section>
  );
}
