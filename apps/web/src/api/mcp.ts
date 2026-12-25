import {
  detailsResponseSchema,
  type McpSettingsDto,
  mcpActionSchema,
  mcpSettingsSchema,
  mcpUndoSchema,
} from "@milestones/contracts";
import { accessTokenListBodySchema } from "@rsauth/contracts";
import { ApiError } from "@web/api/errors";
import { decode, planningResponse, readPage } from "@web/api/planning";

const path = "/v1/mcp/settings";
const connections = "/v1/mcp/connections";
const settingsDetails = detailsResponseSchema(mcpSettingsSchema);
const undone = detailsResponseSchema(mcpUndoSchema);
// A failed call can leave an unusable target. Undo uses the action's own ID.
const historyAction = mcpActionSchema.extend({
  recordId: mcpActionSchema.shape.recordId.catch(null),
});

export async function readMcpSettings(owner: string, signal: AbortSignal) {
  return (await decode(await planningResponse(path, { owner, signal }), settingsDetails)).data;
}

export async function saveMcpSettings(
  owner: string,
  settings: McpSettingsDto,
  signal: AbortSignal
) {
  const body = mcpSettingsSchema.parse(settings);
  const response = await planningResponse(path, { method: "PUT", owner, body, signal });
  return (await decode(response, settingsDetails)).data;
}

export async function listMcpActions(
  owner: string,
  page: { limit: number; offset: number },
  signal: AbortSignal
) {
  const query = new URLSearchParams({ limit: String(page.limit), offset: String(page.offset) });
  const response = await planningResponse(`/v1/mcp/actions?${query}`, { owner, signal });
  return readPage(response, historyAction);
}

/** Takes back what an AI app changed. The server refuses it when the record changed since. */
export async function undoMcpAction(owner: string, id: string, signal: AbortSignal) {
  const undoPath = `/v1/mcp/actions/${encodeURIComponent(id)}/undo`;
  const response = await planningResponse(undoPath, { method: "POST", owner, signal }, 200);
  return (await decode(response, undone)).data;
}

/** Undefined while the server does not offer access tokens. */
export async function listMcpConnections(owner: string, signal: AbortSignal) {
  try {
    const response = await planningResponse(connections, { owner, signal });
    return (await decode(response, accessTokenListBodySchema)).items;
  } catch (error) {
    if (error instanceof ApiError && error.status === 404) return;
    throw error;
  }
}

export async function disconnectMcpConnections(owner: string, signal: AbortSignal, id?: string) {
  const path = id === undefined ? connections : `${connections}/${encodeURIComponent(id)}`;
  await planningResponse(path, { method: "DELETE", owner, signal });
}
