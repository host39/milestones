import {
  type ProviderChatRequest,
  type ProviderDto,
  providerChatRequestSchema,
  type TaskDto,
  type ViewDto,
} from "@milestones/contracts";
import {
  type AssistantAccess,
  type ChatContext,
  changed,
  excludedProject,
  rejectedKey,
  unavailableModel,
} from "@web/assistant/api";
import {
  type DraftKind,
  draftFilter,
  draftKinds,
  draftTitle,
  filterInstruction,
  titleInstruction,
  validFilter,
} from "@web/assistant/draft";
import { ProjectPrivacy, useProjectPrivacy } from "@web/assistant/privacy";
import { Modal } from "@web/workspace/controls";
import { Sparkles } from "lucide-react";
import { type SubmitEvent, useEffect, useState } from "react";

export type AssistantProject = { id: string; title: string };
type PlanningContext = ChatContext & { title: string };
type AssistantTask = Pick<TaskDto, "id" | "title" | "projectId" | "parentTaskId">;
export type AssistantView = Pick<ViewDto, "id" | "projectId" | "title">;
type FilterReview = { viewId: string; apply: (id: string, query: string) => boolean };
export type CreationReview = Partial<Record<DraftKind, (title: string) => boolean>>;
type DraftAction = DraftKind | "draftFilter";
const disclosures = {
  project: {
    label: "Send With Project",
    data: "title, status, progress counts, overdue open top-level task count, and up to 10 task titles and statuses",
  },
  goal: {
    label: "Send With Goal",
    data: "title and counts by status for unarchived projects included in Ask AI",
  },
  task: {
    label: "Send With Task",
    data: "saved title, status, start date, and due date",
  },
  view: {
    label: "Send With View",
    data: "title, layout, and saved filter",
  },
};

function planningContexts(
  project?: AssistantProject,
  goal?: AssistantProject,
  task?: AssistantTask,
  view?: AssistantView
): PlanningContext[] {
  if (task) {
    const { id, title, projectId, parentTaskId } = task;
    return [{ kind: "task", id, title, projectId, parentTaskId }];
  }
  const contexts: PlanningContext[] = [];
  if (project) contexts.push({ kind: "project", id: project.id, title: project.title });
  else if (goal) contexts.push({ kind: "goal", id: goal.id, title: goal.title });
  if (view && project?.id === view.projectId) {
    const { id, title, projectId } = view;
    contexts.push({ kind: "view", id, title, projectId });
  }
  return contexts;
}

function contextKey(contexts: PlanningContext[], viewId?: string) {
  return JSON.stringify([viewId, ...contexts.map(({ title, ...identity }) => identity)]);
}

export function Assistant({
  access,
  enabled,
  project,
  goal,
  task,
  view,
  reviewCreation,
  reviewFilter,
}: {
  access: AssistantAccess;
  enabled: boolean;
  project?: AssistantProject;
  goal?: AssistantProject;
  task?: AssistantTask;
  view?: AssistantView;
  reviewCreation?: CreationReview;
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

  const contexts = planningContexts(project, goal, task, view);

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
          key={contextKey(contexts, reviewFilter?.viewId)}
          applyFilter={reviewFilter ? applyQuery : undefined}
          provider={provider}
          access={access}
          contexts={contexts}
          projectId={project?.id ?? task?.projectId}
          canEditPrivacy={Boolean(project)}
          reviewCreation={reviewCreation}
          close={() => setOpen(false)}
        />
      )}
    </>
  );
}

function Chat({
  provider,
  access,
  contexts,
  projectId,
  canEditPrivacy,
  close,
  reviewCreation,
  applyFilter,
}: {
  provider: ProviderDto;
  access: AssistantAccess;
  contexts: PlanningContext[];
  projectId?: string;
  canEditPrivacy: boolean;
  close: () => void;
  reviewCreation?: CreationReview;
  applyFilter?: (query: string) => boolean;
}) {
  const privacy = useProjectPrivacy(access, projectId);
  const allowed = privacy.excluded ? [] : contexts;
  const creations = draftKinds.filter((kind) => reviewCreation?.[kind]);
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
    const draft =
      action === "draftFilter" && applyFilter ? action : creations.find((kind) => kind === action);
    const text = prompt.trim();
    const parsed = providerChatRequestSchema.safeParse({
      prompt: draft ? `${text}\n\n${draftInstruction(draft)}` : text,
      model: provider.model,
      destination: provider.destination,
      sendPrompt: true,
    });
    if (!parsed.success) {
      setError("Enter a prompt of up to 4,096 bytes without control characters.");
      return;
    }
    await perform(
      parsed.data,
      draft,
      allowed.find((context) => context.kind === action)
    );
  }

  async function perform(
    input: ProviderChatRequest,
    action: DraftAction | undefined,
    sharedContext?: ChatContext
  ) {
    const turn = new AbortController();
    setAbort(turn);
    setSending(true);
    setError("");
    setResponse("");
    setProposal(undefined);
    let draft = "";
    try {
      await access.send(
        input,
        (text) => {
          if (turn.signal.aborted) return;
          if (action) draft = (draft + text).slice(0, 1025);
          else setResponse((answer) => answer + text);
        },
        turn.signal,
        sharedContext
      );
      if (action && !turn.signal.aborted) {
        const text = action === "draftFilter" ? draftFilter(draft) : draftTitle(draft, action);
        if (text) setProposal({ action, text });
        else setError(invalidDraft(action));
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
        {allowed.map((context) => (
          <ContextNotice key={context.kind} context={context} />
        ))}
        {creations.length > 0 && (
          <p>Draft titles use your prompt. You can edit the proposal before creating anything.</p>
        )}
        {applyFilter && <p>Draft Filter sends your prompt and examples from the filter syntax.</p>}
        {proposal && proposal.action !== "draftFilter" && (
          <TitleDraft
            kind={proposal.action}
            title={proposal.text}
            onReview={(kind, title) => {
              if (reviewCreation?.[kind]?.(title)) close();
              else
                setError(
                  `The ${kind.toLowerCase()} form is unavailable. Try again from the current page.`
                );
            }}
          />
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
          {creations.map((kind) => (
            <button
              key={kind}
              type="submit"
              name={kind}
              className="control"
              disabled={sending || !prompt.trim()}
            >
              Draft {kind} Title
            </button>
          ))}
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
          {allowed.map((context) => (
            <button
              key={context.kind}
              type="submit"
              name={context.kind}
              className="control"
              disabled={sending || privacy.saving || !prompt.trim()}
            >
              {disclosures[context.kind].label}
            </button>
          ))}
        </div>
        <ProjectPrivacy privacy={privacy} canEdit={canEditPrivacy} disabled={sending} />
      </form>
    </Modal>
  );
}

function ContextNotice({ context }: { context: PlanningContext }) {
  const { label, data } = disclosures[context.kind];
  return (
    <p>
      {label} also shares {context.title}’s {data} with this provider.
      {context.kind === "view" && " Temporary filters stay in Milestones."}
    </p>
  );
}

function TitleDraft({
  kind,
  title,
  onReview,
}: {
  kind: DraftKind;
  title: string;
  onReview: (kind: DraftKind, title: string) => void;
}) {
  return (
    <section aria-label={`${kind} Draft`}>
      <p>{title}</p>
      <button type="button" className="control" onClick={() => onReview(kind, title)}>
        Review {kind}
      </button>
    </section>
  );
}

function draftInstruction(action: DraftAction) {
  return action === "draftFilter" ? filterInstruction : titleInstruction(action);
}

function invalidDraft(action: DraftAction) {
  return action === "draftFilter"
    ? "The assistant did not return a valid query draft."
    : `The assistant did not return a valid ${action.toLowerCase()} title.`;
}

function explain(failure: unknown) {
  switch (failure instanceof Error && failure.message) {
    case changed:
      return "The provider settings changed. Close Ask AI and check the new settings.";
    case rejectedKey:
      return "The provider rejected the credentials. Ask the server administrator to check the API key and its permissions.";
    case unavailableModel:
      return "The provider could not find the model or endpoint. Ask the server administrator to check the model name, access, and base URL.";
    case excludedProject:
      return "This project is excluded from Ask AI.";
    default:
      return "The assistant could not complete the request. Try again.";
  }
}
