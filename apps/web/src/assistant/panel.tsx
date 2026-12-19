import {
  type ProviderChatRequest,
  type ProviderDto,
  providerChatRequestSchema,
} from "@milestones/contracts";
import { type AssistantAccess, changed } from "@web/assistant/api";
import { draftTitle, titleInstruction } from "@web/assistant/draft";
import { Modal } from "@web/workspace/controls";
import { Sparkles } from "lucide-react";
import { type SubmitEvent, useEffect, useState } from "react";

export type AssistantProject = { id: string; title: string };

export function Assistant({
  access,
  enabled,
  project,
  reviewTask,
}: {
  access: AssistantAccess;
  enabled: boolean;
  project?: AssistantProject;
  reviewTask?: (projectId: string, title: string) => boolean;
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
          review={
            project && reviewTask
              ? (title) => {
                  if (!reviewTask(project.id, title)) return false;
                  setOpen(false);
                  return true;
                }
              : undefined
          }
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
  review,
}: {
  provider: ProviderDto;
  send: AssistantAccess["send"];
  project?: AssistantProject;
  close: () => void;
  review?: (title: string) => boolean;
}) {
  const [prompt, setPrompt] = useState("");
  const [response, setResponse] = useState("");
  const [error, setError] = useState("");
  const [sending, setSending] = useState(false);
  const [title, setTitle] = useState<string>();
  const [abort, setAbort] = useState<AbortController>();
  useEffect(() => () => abort?.abort(), [abort]);

  async function submit(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault();
    if (sending) return;
    const action = event.nativeEvent.submitter?.getAttribute("name");
    const drafting = action === "draftTask" && Boolean(review);
    const text = prompt.trim();
    const parsed = providerChatRequestSchema.safeParse({
      prompt: drafting ? `${text}\n\n${titleInstruction}` : text,
      model: provider.model,
      destination: provider.destination,
      sendPrompt: true,
    });
    if (!parsed.success) {
      setError("Enter a prompt of up to 4,096 bytes without control characters.");
      return;
    }
    await perform(parsed.data, drafting, action === "shareProject");
  }

  async function perform(input: ProviderChatRequest, drafting: boolean, shareProject: boolean) {
    const turn = new AbortController();
    setAbort(turn);
    setSending(true);
    setError("");
    setResponse("");
    setTitle(undefined);
    let draft = "";
    try {
      await send(
        input,
        (text) => {
          if (turn.signal.aborted) return;
          if (drafting) draft = (draft + text).slice(0, 1025);
          else setResponse((answer) => answer + text);
        },
        turn.signal,
        shareProject ? project?.id : undefined
      );
      if (drafting && !turn.signal.aborted) {
        const result = draftTitle(draft);
        if (result) setTitle(result);
        else setError("The assistant did not return a valid task title.");
      }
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
        {review && <p>Draft Task Title sends your prompt and asks for one task title in JSON.</p>}
        {title && (
          <section aria-label="Task Draft">
            <p>{title}</p>
            <button
              type="button"
              className="control"
              onClick={() => {
                if (!review?.(title))
                  setError("The task editor is unavailable. Check your project and try again.");
              }}
            >
              Review Task
            </button>
          </section>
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
          {review && (
            <button
              type="submit"
              name="draftTask"
              className="control"
              disabled={sending || !prompt.trim()}
            >
              Draft Task Title
            </button>
          )}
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
