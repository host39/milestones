import {
  type ProviderChatRequest,
  type ProviderDto,
  providerChatRequestSchema,
  type SaveAssistantReply,
  saveAssistantReplySchema,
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
  draftTaskChange,
  draftTitle,
  filterInstruction,
  type TaskChangeDraft,
  taskChangeInstruction,
  titleInstruction,
  validFilter,
} from "@web/assistant/draft";
import { AssistantHistory } from "@web/assistant/history";
import { ProjectPrivacy, useProjectPrivacy } from "@web/assistant/privacy";
import { taskPriority, taskStatus } from "@web/planning/lists";
import { Modal } from "@web/workspace/controls";
import { Sparkles } from "lucide-react";
import { type SubmitEvent, useEffect, useState } from "react";

export type AssistantProject = { id: string; title: string };
type PlanningContext = ChatContext & { title: string };
type AssistantTask = Pick<TaskDto, "id" | "title" | "projectId" | "parentTaskId">;
export type AssistantView = Pick<ViewDto, "id" | "projectId" | "title">;
type FilterReview = { viewId: string; apply: (id: string, query: string) => boolean };
export type CreationReview = Partial<Record<DraftKind, (title: string) => boolean>>;
export type TaskChangeReview = { identity: string; apply: (change: TaskChangeDraft) => boolean };
type DraftAction = DraftKind | "draftFilter" | "draftTaskChange";
type Proposal =
  | { action: DraftKind | "draftFilter"; text: string }
  | { action: "draftTaskChange"; change: TaskChangeDraft };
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

function contextKey(contexts: PlanningContext[], viewId?: string, taskReview?: string) {
  return JSON.stringify([
    viewId,
    taskReview,
    ...contexts.map(({ title, ...identity }) => identity),
  ]);
}

type AssistantContext = {
  access: AssistantAccess;
  project?: AssistantProject;
  goal?: AssistantProject;
  task?: AssistantTask;
  view?: AssistantView;
  reviewCreation?: CreationReview;
  reviewFilter?: FilterReview;
  reviewTaskChange?: TaskChangeReview;
};

/** The provider someone set up, read again each time the panel closes. */
export function useProvider(access: AssistantAccess, enabled: boolean, open: boolean) {
  const [provider, setProvider] = useState<ProviderDto | null>(null);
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
  return enabled ? provider : null;
}

export function Assistant({ enabled, ...context }: AssistantContext & { enabled: boolean }) {
  const [open, setOpen] = useState(false);
  const provider = useProvider(context.access, enabled, open);
  if (!provider) return null;
  return (
    <>
      <button type="button" className="control" onClick={() => setOpen(true)}>
        <Sparkles size={15} aria-hidden="true" /> Ask AI
      </button>
      {open && <AssistantPanel {...context} provider={provider} close={() => setOpen(false)} />}
    </>
  );
}

export function AssistantPanel({
  access,
  provider,
  project,
  goal,
  task,
  view,
  reviewCreation,
  reviewFilter,
  reviewTaskChange,
  initialPrompt,
  close,
}: AssistantContext & { provider: ProviderDto; initialPrompt?: string; close: () => void }) {
  const contexts = planningContexts(project, goal, task, view);

  function applyQuery(query: string) {
    if (!reviewFilter?.apply(reviewFilter.viewId, query)) return false;
    close();
    return true;
  }
  return (
    <Chat
      key={contextKey(contexts, reviewFilter?.viewId, reviewTaskChange?.identity)}
      initialPrompt={initialPrompt}
      applyFilter={reviewFilter ? applyQuery : undefined}
      provider={provider}
      access={access}
      contexts={contexts}
      projectId={project?.id ?? task?.projectId}
      canEditPrivacy={Boolean(project)}
      reviewCreation={reviewCreation}
      reviewTaskChange={reviewTaskChange?.apply}
      close={close}
    />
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
  reviewTaskChange,
  applyFilter,
  initialPrompt = "",
}: {
  provider: ProviderDto;
  access: AssistantAccess;
  contexts: PlanningContext[];
  projectId?: string;
  canEditPrivacy: boolean;
  close: () => void;
  reviewCreation?: CreationReview;
  reviewTaskChange?: TaskChangeReview["apply"];
  applyFilter?: (query: string) => boolean;
  initialPrompt?: string;
}) {
  const privacy = useProjectPrivacy(access, projectId);
  const allowed = privacy.excluded ? [] : contexts;
  const taskDraftScope = taskDraftContext(allowed, privacy, reviewTaskChange);
  const creations = draftKinds.filter((kind) => reviewCreation?.[kind]);
  const [prompt, setPrompt] = useState(initialPrompt);
  const [response, setResponse] = useState("");
  const [completedReply, setCompletedReply] = useState<SaveAssistantReply>();
  const [error, setError] = useState("");
  const [sending, setSending] = useState(false);
  const [proposal, setProposal] = useState<Proposal>();
  const [abort, setAbort] = useState<AbortController>();
  useEffect(() => () => abort?.abort(), [abort]);

  async function submit(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault();
    if (sending) return;
    const action = event.nativeEvent.submitter?.getAttribute("name");
    if (action === "draftTaskChange" && !taskDraftScope) return;
    const draft = draftAction(action, creations, Boolean(applyFilter));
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
      draft === "draftTaskChange"
        ? taskDraftScope
        : allowed.find((context) => context.kind === action)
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
    setCompletedReply(undefined);
    setProposal(undefined);
    let draft = "";
    let answer = "";
    try {
      await access.send(
        input,
        (text) => {
          if (turn.signal.aborted) return;
          if (action) draft = (draft + text).slice(0, 1025);
          else {
            answer += text;
            setResponse(answer);
          }
        },
        turn.signal,
        sharedContext
      );
      if (action && !turn.signal.aborted) {
        const proposed = readProposal(action, draft);
        if (proposed) setProposal(proposed);
        else setError(invalidDraft(action));
      } else if (!turn.signal.aborted) {
        const saved = saveAssistantReplySchema.safeParse({
          id: crypto.randomUUID(),
          prompt: input.prompt,
          reply: answer,
        });
        if (saved.success) setCompletedReply(saved.data);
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
          <ContextNotice key={context.kind} context={context} draft={context === taskDraftScope} />
        ))}
        {creations.length > 0 && (
          <p>Draft titles use your prompt. You can edit the proposal before creating anything.</p>
        )}
        {applyFilter && <p>Draft Filter sends your prompt and examples from the filter syntax.</p>}
        {proposal && proposal.action !== "draftFilter" && proposal.action !== "draftTaskChange" && (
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
        {proposal?.action === "draftTaskChange" && taskDraftScope && (
          <TaskProposal
            change={proposal.change}
            onReview={() => {
              if (reviewTaskChange?.(proposal.change)) close();
              else setError("The task form changed. Try again from the current task.");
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
          {taskDraftScope && (
            <button
              type="submit"
              name="draftTaskChange"
              className="control"
              disabled={sending || !prompt.trim()}
            >
              Draft Changes With Task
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
        <AssistantHistory access={access} reply={completedReply} />
      </form>
    </Modal>
  );
}

function ContextNotice({ context, draft }: { context: PlanningContext; draft: boolean }) {
  const { label, data } = disclosures[context.kind];
  return (
    <p>
      {draft ? `${label} and Draft Changes With Task also share` : `${label} also shares`}{" "}
      {context.title}’s {data} with this provider.
      {context.kind === "view" && " Temporary filters stay in Milestones."}
    </p>
  );
}

function TaskProposal({ change, onReview }: { change: TaskChangeDraft; onReview: () => void }) {
  return (
    <section aria-label="Task Change Draft">
      <dl className="detail-fields">
        {change.status && (
          <div>
            <dt>Status</dt>
            <dd>{taskStatus[change.status]}</dd>
          </div>
        )}
        {change.priority && (
          <div>
            <dt>Priority</dt>
            <dd>{taskPriority[change.priority]}</dd>
          </div>
        )}
      </dl>
      <button type="button" className="control" onClick={onReview}>
        Review Task Changes
      </button>
    </section>
  );
}

function draftAction(action: string | null | undefined, creations: DraftKind[], filter: boolean) {
  if (action === "draftTaskChange" || (action === "draftFilter" && filter)) return action;
  return creations.find((kind) => kind === action);
}

function taskDraftContext(
  contexts: PlanningContext[],
  { excluded, saving, error }: ReturnType<typeof useProjectPrivacy>,
  review?: TaskChangeReview["apply"]
) {
  if (review && excluded === false && !saving && !error)
    return contexts.find((context) => context.kind === "task");
}

function readProposal(action: DraftAction, response: string): Proposal | undefined {
  if (action === "draftTaskChange") {
    const change = draftTaskChange(response);
    return change ? { action, change } : undefined;
  }
  const text = action === "draftFilter" ? draftFilter(response) : draftTitle(response, action);
  return text ? { action, text } : undefined;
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
  if (action === "draftTaskChange") return taskChangeInstruction;
  return action === "draftFilter" ? filterInstruction : titleInstruction(action);
}

function invalidDraft(action: DraftAction) {
  if (action === "draftTaskChange") return "The assistant did not return a valid task change.";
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
