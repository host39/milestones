import { type ProviderDto, providerChatRequestSchema } from "@milestones/contracts";
import { type AssistantAccess, changed } from "@web/assistant/api";
import { Modal } from "@web/workspace/controls";
import { Sparkles } from "lucide-react";
import { type SubmitEvent, useEffect, useState } from "react";

export type AssistantProject = { id: string; title: string };

export function Assistant({
  access,
  enabled,
  project,
}: {
  access: AssistantAccess;
  enabled: boolean;
  project?: AssistantProject;
}) {
  const [provider, setProvider] = useState<ProviderDto | null>(null);
  const [open, setOpen] = useState(false);
  useEffect(() => {
    if (!enabled || open) return;
    const abort = new AbortController();
    void access.load(abort.signal).then(
      (settings) => {
        if (!abort.signal.aborted) setProvider(settings);
      },
      () => {
        if (!abort.signal.aborted) setProvider(null);
      }
    );
    return () => abort.abort();
  }, [access, enabled, open]);

  if (!provider || !enabled) return null;
  return (
    <>
      <button type="button" className="control" onClick={() => setOpen(true)}>
        <Sparkles size={15} aria-hidden="true" /> Ask AI
      </button>
      {open && (
        <Chat
          key={project?.id}
          provider={provider}
          send={access.send}
          project={project}
          close={() => setOpen(false)}
        />
      )}
    </>
  );
}

function Chat({
  provider,
  send,
  project,
  close,
}: {
  provider: ProviderDto;
  send: AssistantAccess["send"];
  project?: AssistantProject;
  close: () => void;
}) {
  const [prompt, setPrompt] = useState("");
  const [response, setResponse] = useState("");
  const [error, setError] = useState("");
  const [sending, setSending] = useState(false);
  const [abort, setAbort] = useState<AbortController>();
  useEffect(() => () => abort?.abort(), [abort]);

  async function submit(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault();
    if (sending) return;
    const parsed = providerChatRequestSchema.safeParse({
      prompt: prompt.trim(),
      model: provider.model,
      destination: provider.destination,
      sendPrompt: true,
    });
    if (!parsed.success) {
      setError("Enter a prompt of up to 4,096 bytes without control characters.");
      return;
    }
    const shareProject = event.nativeEvent.submitter?.getAttribute("name") === "shareProject";
    const turn = new AbortController();
    setAbort(turn);
    setSending(true);
    setError("");
    setResponse("");
    try {
      await send(
        parsed.data,
        (text) => {
          if (!turn.signal.aborted) setResponse((answer) => answer + text);
        },
        turn.signal,
        shareProject ? project?.id : undefined
      );
    } catch (failure) {
      if (!turn.signal.aborted) {
        setError(explain(failure));
      }
    } finally {
      if (!turn.signal.aborted) setSending(false);
    }
  }

  return (
    <Modal title="Ask AI" close={close}>
      <form className="dialog-form" onSubmit={(event) => void submit(event)}>
        <p>
          Send your prompt to {provider.model} at {provider.destination}.
        </p>
        <label>
          Prompt
          <textarea
            value={prompt}
            maxLength={4096}
            required
            disabled={sending}
            onChange={(event) => setPrompt(event.currentTarget.value)}
          />
        </label>
        {project && (
          <p>
            Send With Project also shares {project.title}’s title, status, progress counts, and up
            to 10 task titles and statuses with this provider.
          </p>
        )}
        {sending && <p role="status">Waiting for the assistant…</p>}
        {error && <p role="alert">{error}</p>}
        {response && (
          <section aria-label="Response">
            <pre className="assistant-response">{response}</pre>
          </section>
        )}
        <div className="form-actions">
          <button type="submit" className="primary" disabled={sending || !prompt.trim()}>
            Send Prompt
          </button>
          {project && (
            <button
              type="submit"
              name="shareProject"
              className="control"
              disabled={sending || !prompt.trim()}
            >
              Send With Project
            </button>
          )}
        </div>
      </form>
    </Modal>
  );
}

function explain(failure: unknown) {
  return failure instanceof Error && failure.message === changed
    ? "The provider settings changed. Close Ask AI and check the new settings."
    : "The assistant could not complete the request. Try again.";
}
