import {
  detailsResponseSchema,
  type ProviderChatRequest,
  type ProviderDto,
  providerProjectChatRequestSchema,
  providerSchema,
} from "@milestones/contracts";
import { browserFetch } from "@web/api/browser";
import { z } from "zod";

export const providerResponse = detailsResponseSchema(providerSchema.nullable());
export const chatPath = "/v1/ai/chat";
export const providerPath = "/v1/ai/provider";

export type AssistantAccess = {
  load: (signal: AbortSignal) => Promise<ProviderDto | null>;
  send: (
    request: ProviderChatRequest,
    onText: (text: string) => void,
    signal: AbortSignal,
    projectId?: string
  ) => Promise<void>;
};

const textResponse = z.strictObject({ text: z.string() });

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
        const prefix = "event: text\ndata: ";
        if (!frame.startsWith(prefix)) throw new Error();
        onText(textResponse.parse(JSON.parse(frame.slice(prefix.length))).text);
        end = buffer.indexOf("\n\n");
      }
    }
    throw new Error();
  } finally {
    await reader.cancel().catch(() => undefined);
    reader.releaseLock();
  }
}

export const changed = "PROVIDER_SETTINGS_CHANGED";

export function browserAssistant(owner: string): AssistantAccess {
  return {
    async load(signal) {
      const response = await browserFetch(providerPath, { owner, signal });
      if (!response.ok) throw new Error();
      return providerResponse.parse(await response.json()).data;
    },
    async send(turn, onText, signal, projectId) {
      const path = projectId ? `/v1/ai/projects/${encodeURIComponent(projectId)}/chat` : chatPath;
      const body = projectId
        ? providerProjectChatRequestSchema.parse({ turn, sendProjectData: true })
        : turn;
      const response = await browserFetch(path, { body, owner, signal, timeoutMs: 65000 });
      if (response.status === 409) throw new Error(changed);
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
