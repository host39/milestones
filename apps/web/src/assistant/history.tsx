import type { AssistantReplyDto, SaveAssistantReply } from "@milestones/contracts";
import type { AssistantAccess } from "@web/assistant/api";
import { useEffect, useRef, useState } from "react";

type Saved = { revision: number; items: AssistantReplyDto[] | "failed" };
const savedAt = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

export function AssistantHistory({
  access,
  reply,
}: {
  access: AssistantAccess;
  reply?: SaveAssistantReply;
}) {
  const [open, setOpen] = useState(false);
  const [revision, refresh] = useState(0);
  const [loaded, setLoaded] = useState<Saved>();
  const [saved, setSaved] = useState<string>();
  const [clearing, setClearing] = useState(false);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  const request = useRef<AbortController>(null);
  useEffect(() => () => request.current?.abort(), []);
  useEffect(() => {
    if (!open) return;
    const controller = new AbortController();
    void access.history(controller.signal).then(
      (items) => {
        if (!controller.signal.aborted) setLoaded({ revision, items });
      },
      () => {
        if (!controller.signal.aborted) setLoaded({ revision, items: "failed" });
      }
    );
    return () => controller.abort();
  }, [access, open, revision]);

  async function change(input?: SaveAssistantReply) {
    if (request.current) return;
    const controller = new AbortController();
    request.current = controller;
    setPending(true);
    setError("");
    try {
      if (input) {
        await access.saveReply(input, controller.signal);
        setSaved(input.id);
        setOpen(true);
      } else {
        await access.clearHistory(controller.signal);
        setClearing(false);
      }
      refresh((number) => number + 1);
    } catch {
      if (!controller.signal.aborted) setError("Couldn’t update saved replies.");
    } finally {
      request.current = null;
      if (!controller.signal.aborted) setPending(false);
    }
  }

  const items = loaded?.revision === revision ? loaded.items : undefined;
  return (
    <section aria-label="Assistant History" className="detail-section">
      {reply && (
        <button
          type="button"
          className="control"
          disabled={pending || saved === reply.id}
          onClick={() => void change(reply)}
        >
          {saved === reply.id ? "Reply Saved" : "Save Reply"}
        </button>
      )}
      <details open={open} onToggle={(event) => setOpen(event.currentTarget.open)}>
        <summary>Saved Replies</summary>
        {open && <SavedReplies items={items} />}
        {Array.isArray(items) && items.length > 0 && (
          <div className="form-actions">
            {clearing ? (
              <>
                <button
                  type="button"
                  className="control"
                  disabled={pending}
                  onClick={() => setClearing(false)}
                >
                  Cancel
                </button>
                <button
                  type="button"
                  className="control"
                  disabled={pending}
                  onClick={() => void change()}
                >
                  Confirm Clear History
                </button>
              </>
            ) : (
              <button
                type="button"
                className="control"
                disabled={pending}
                onClick={() => setClearing(true)}
              >
                Clear History
              </button>
            )}
          </div>
        )}
      </details>
      {error && <p role="alert">{error}</p>}
    </section>
  );
}

function SavedReplies({ items }: { items?: Saved["items"] }) {
  if (!items) return <p role="status">Loading saved replies…</p>;
  if (items === "failed") return <p role="alert">Couldn’t load saved replies.</p>;
  if (!items.length) return <p>No saved replies.</p>;
  return items.map(({ id, createdAt, prompt, reply }) => (
    <details key={id} className="detail-section">
      <summary>{prompt.length > 80 ? `${prompt.slice(0, 77)}…` : prompt}</summary>
      <time dateTime={createdAt}>{savedAt.format(new Date(createdAt))}</time>
      <pre className="assistant-response">{prompt}</pre>
      <pre className="assistant-response">{reply}</pre>
    </details>
  ));
}
