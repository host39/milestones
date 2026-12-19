import {
  type ProviderChatRequest,
  type ProviderDto,
  providerChatRequestSchema,
} from "@milestones/contracts";
import { type AssistantAccess, changed } from "@web/assistant/api";
import {
  draftFilter,
  draftTitle,
  filterInstruction,
  titleInstruction,
  validFilter,
} from "@web/assistant/draft";
import { Modal } from "@web/workspace/controls";
import { Sparkles } from "lucide-react";
import { type SubmitEvent, useEffect, useState } from "react";

export type AssistantProject = { id: string; title: string };
type FilterReview = { viewId: string; apply: (id: string, query: string) => boolean };
const draftActions = {
  draftTask: {
    instruction: titleInstruction,
    parse: draftTitle,
    invalid: "The assistant did not return a valid task title.",
  },
  draftFilter: {
    instruction: filterInstruction,
    parse: draftFilter,
    invalid: "The assistant did not return a valid query draft.",
  },
};
type DraftAction = keyof typeof draftActions;

export function Assistant({
  access,
  enabled,
  project,
  reviewTask,
  reviewFilter,
}: {
  access: AssistantAccess;
  enabled: boolean;
  project?: AssistantProject;
  reviewTask?: (projectId: string, title: string) => boolean;
  reviewFilter?: FilterReview;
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

  function applyQuery(query: string) {
    if (!reviewFilter?.apply(reviewFilter.viewId, query)) return false;
    setOpen(false);
    return true;
  }
  return (
    <>
      <button type="button" className="control" onClick={() => setOpen(true)}>
        <Sparkles size={15} aria-hidden="true" /> Ask AI
      </button>
      {open && (
        <Chat
          key={JSON.stringify([project?.id, reviewFilter?.viewId])}
          applyFilter={reviewFilter ? applyQuery : undefined}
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
  applyFilter,
}: {
  provider: ProviderDto;
  send: AssistantAccess["send"];
  project?: AssistantProject;
  close: () => void;
  review?: (title: string) => boolean;
  applyFilter?: (query: string) => boolean;
}) {
  const [prompt, setPrompt] = useState("");
  const [response, setResponse] = useState("");
  const [error, setError] = useState("");
  const [sending, setSending] = useState(false);
  const [proposal, setProposal] = useState<{ action: DraftAction; text: string }>();
  const [abort, setAbort] = useState<AbortController>();
  useEffect(() => () => abort?.abort(), [abort]);

  async function submit(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault();
    if (sending) return;
    const action = event.nativeEvent.submitter?.getAttribute("name");
    const draft = allowedDraft(action, Boolean(review), Boolean(applyFilter));
    const text = prompt.trim();
    const parsed = providerChatRequestSchema.safeParse({
      prompt: draft ? `${text}\n\n${draftActions[draft].instruction}` : text,
      model: provider.model,
      destination: provider.destination,
      sendPrompt: true,
    });
    if (!parsed.success) {
      setError("Enter a prompt of up to 4,096 bytes without control characters.");
      return;
    }
    await perform(parsed.data, draft, action === "shareProject");
  }

  async function perform(
    input: ProviderChatRequest,
    action: DraftAction | undefined,
    shareProject: boolean
  ) {
    const turn = new AbortController();
    setAbort(turn);
    setSending(true);
    setError("");
    setResponse("");
    setProposal(undefined);
    let draft = "";
    try {
      await send(
        input,
        (text) => {
          if (turn.signal.aborted) return;
          if (action) draft = (draft + text).slice(0, 1025);
          else setResponse((answer) => answer + text);
        },
        turn.signal,
        shareProject ? project?.id : undefined
      );
      if (action && !turn.signal.aborted) {
        const selected = draftActions[action];
        const text = selected.parse(draft);
        if (text) setProposal({ action, text });
        else setError(selected.invalid);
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
    <Modal title="Ask AI" close={close} variant="assistant-dialog">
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
        {applyFilter && <p>Draft Filter sends your prompt and examples from the filter syntax.</p>}
        {proposal?.action === "draftTask" && (
          <section aria-label="Task Draft">
            <p>{proposal.text}</p>
            <button
              type="button"
              className="control"
              onClick={() => {
                if (!review?.(proposal.text))
                  setError("The task editor is unavailable. Check your project and try again.");
              }}
            >
              Review Task
            </button>
          </section>
        )}
        {proposal?.action === "draftFilter" && (
          <section aria-label="Filter Draft">
            <label>
              Draft Filter Query
              <input
                value={proposal.text}
                maxLength={1024}
                onChange={(event) => setProposal({ ...proposal, text: event.currentTarget.value })}
              />
            </label>
            <button
              type="button"
              className="control"
              disabled={!validFilter(proposal.text.trim())}
              onClick={() => {
                if (!applyFilter?.(proposal.text.trim()))
                  setError("The saved view changed. Try again from the current view.");
              }}
            >
              Apply Draft Filter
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
          {applyFilter && (
            <button
              type="submit"
              name="draftFilter"
              className="control"
              disabled={sending || !prompt.trim()}
            >
              Draft Filter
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

function allowedDraft(action: string | null | undefined, task: boolean, filter: boolean) {
  if (action === "draftTask" && task) return action;
  if (action === "draftFilter" && filter) return action;
}

function explain(failure: unknown) {
  return failure instanceof Error && failure.message === changed
    ? "The provider settings changed. Close Ask AI and check the new settings."
    : "The assistant could not complete the request. Try again.";
}
