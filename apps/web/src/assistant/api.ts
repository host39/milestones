import {
  type AssistantReplyDto,
  assistantReplySchema,
  detailsResponseSchema,
  type ProviderChatRequest,
  type ProviderDto,
  projectAssistantPreferenceSchema,
  providerGoalChatRequestSchema,
  providerProjectChatRequestSchema,
  providerSchema,
  providerTaskChatRequestSchema,
  providerViewChatRequestSchema,
  type SaveAssistantReply,
  saveAssistantReplySchema,
} from "@milestones/contracts";
import { browserFetch } from "@web/api/browser";
import { z } from "zod";

export const providerResponse = detailsResponseSchema(providerSchema.nullable());
export const projectPrivacyResponse = detailsResponseSchema(projectAssistantPreferenceSchema);
export const chatPath = "/v1/ai/chat";
export const providerPath = "/v1/ai/provider";
export const historyPath = "/v1/ai/history";
export const historyResponse = detailsResponseSchema(assistantReplySchema.array().max(20));

export type ChatContext =
  | { kind: "project" | "goal"; id: string }
  | { kind: "view"; id: string; projectId: string }
  | { kind: "task"; id: string; projectId: string; parentTaskId: string | null };

export type AssistantAccess = {
  load: (signal: AbortSignal) => Promise<ProviderDto | null>;
  history: (signal: AbortSignal) => Promise<AssistantReplyDto[]>;
  saveReply: (reply: SaveAssistantReply, signal: AbortSignal) => Promise<void>;
  clearHistory: (signal: AbortSignal) => Promise<void>;
  privacy: (projectId: string, signal: AbortSignal, excluded?: boolean) => Promise<boolean>;
  send: (
    request: ProviderChatRequest,
    onText: (text: string) => void,
    signal: AbortSignal,
    context?: ChatContext
  ) => Promise<void>;
};

const textResponse = z.strictObject({ text: z.string() });
export const changed = "PROVIDER_SETTINGS_CHANGED";
export const excludedProject = "PROJECT_ASSISTANT_EXCLUDED";
export const rejectedKey = "PROVIDER_KEY_REJECTED";
export const unavailableModel = "PROVIDER_MODEL_UNAVAILABLE";
const rejected = z.strictObject({ code: z.enum([rejectedKey, unavailableModel]) });

function routeFrame(frame: string, onText: (text: string) => void) {
  const error = "event: error\ndata: ";
  if (frame.startsWith(error)) {
    const parsed = rejected.safeParse(JSON.parse(frame.slice(error.length)));
    throw new Error(parsed.data?.code);
  }
  const prefix = "event: text\ndata: ";
  if (!frame.startsWith(prefix)) throw new Error();
  onText(textResponse.parse(JSON.parse(frame.slice(prefix.length))).text);
}

export async function readTurn(body: ReadableStream<Uint8Array>, onText: (text: string) => void) {
  const reader = body.getReader();
  const decoder = new TextDecoder("utf-8", { fatal: true });
  let buffer = "";
  let bytes = 0;
  try {
    for (;;) {
      const chunk = await reader.read();
      if (chunk.done) break;
      bytes += chunk.value.length;
      if (bytes > 512 * 1024) throw new Error();
      buffer += decoder.decode(chunk.value, { stream: true });
      let end = buffer.indexOf("\n\n");
      while (end !== -1) {
        const frame = buffer.slice(0, end);
        buffer = buffer.slice(end + 2);
        if (frame === "event: done\ndata: {}") return;
        routeFrame(frame, onText);
        end = buffer.indexOf("\n\n");
      }
    }
    throw new Error();
  } finally {
    await reader.cancel().catch(() => undefined);
    reader.releaseLock();
  }
}

function request(turn: ProviderChatRequest, context?: ChatContext) {
  switch (context?.kind) {
    case "project":
      return {
        path: `/v1/ai/projects/${encodeURIComponent(context.id)}/chat`,
        body: providerProjectChatRequestSchema.parse({ turn, sendProjectData: true }),
      };
    case "goal":
      return {
        path: `/v1/ai/goals/${encodeURIComponent(context.id)}/chat`,
        body: providerGoalChatRequestSchema.parse({ turn, sendGoalData: true }),
      };
    case "view":
      return {
        path: `/v1/ai/projects/${encodeURIComponent(context.projectId)}/views/${encodeURIComponent(context.id)}/chat`,
        body: providerViewChatRequestSchema.parse({ turn, sendViewData: true }),
      };
    case "task": {
      const project = encodeURIComponent(context.projectId);
      const task = encodeURIComponent(context.id);
      const item = context.parentTaskId
        ? `${encodeURIComponent(context.parentTaskId)}/subtasks/${task}`
        : task;
      return {
        path: `/v1/ai/projects/${project}/tasks/${item}/chat`,
        body: providerTaskChatRequestSchema.parse({ turn, sendTaskData: true }),
      };
    }
    default:
      return { path: chatPath, body: turn };
  }
}

export function browserAssistant(owner: string): AssistantAccess {
  return {
    async load(signal) {
      const response = await browserFetch(providerPath, { owner, signal });
      if (!response.ok) throw new Error();
      return providerResponse.parse(await response.json()).data;
    },
    async history(signal) {
      const result = await browserFetch(historyPath, { owner, signal });
      if (!result.ok) throw new Error();
      return historyResponse.parse(await result.json()).data;
    },
    async saveReply(reply, signal) {
      const result = await browserFetch(historyPath, {
        body: saveAssistantReplySchema.parse(reply),
        owner,
        signal,
      });
      if (result.status !== 204) throw new Error();
    },
    async clearHistory(signal) {
      const result = await browserFetch(`${historyPath}/clear`, { method: "POST", owner, signal });
      if (result.status !== 204) throw new Error();
    },
    async privacy(projectId, signal, excluded) {
      const path = `/v1/ai/projects/${encodeURIComponent(projectId)}/privacy`;
      const write =
        excluded === undefined ? undefined : { method: "PUT" as const, body: { excluded } };
      const response = await browserFetch(path, { ...write, owner, signal });
      if (!response.ok) throw new Error();
      return projectPrivacyResponse.parse(await response.json()).data.excluded;
    },
    async send(turn, onText, signal, context) {
      const { path, body } = request(turn, context);
      const response = await browserFetch(path, { body, owner, signal, timeoutMs: 65000 });
      if (response.status === 409) throw new Error(changed);
      if (response.status === 422) throw new Error(excludedProject);
      if (
        !response.ok ||
        !response.body ||
        response.headers.get("Content-Type")?.split(";")[0] !== "text/event-stream"
      )
        throw new Error();
      await readTurn(response.body, onText);
    },
  };
}
