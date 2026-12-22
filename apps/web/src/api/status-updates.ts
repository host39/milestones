import {
  detailsResponseSchema,
  listResponseSchema,
  type SaveStatusUpdateRequest,
  type StatusUpdateDto,
  saveStatusUpdateSchema,
  statusUpdateSchema,
} from "@milestones/contracts";
import { decode, planningResponse } from "@web/api/planning";
import type { SharedItem } from "@web/api/sharing";

type Item = Pick<SharedItem, "kind" | "id">;
type Request = { owner: string; signal: AbortSignal };

const list = listResponseSchema(statusUpdateSchema);
const detail = detailsResponseSchema(statusUpdateSchema);

function updatesPath({ kind, id }: Item) {
  return `/v1/${kind}s/${encodeURIComponent(id)}/status-updates`;
}

function updatePath({ kind, itemId, id }: StatusUpdateDto) {
  return `${updatesPath({ kind, id: itemId })}/${encodeURIComponent(id)}`;
}

/** The newest update of every goal and project. */
export async function listLatestUpdates(request: Request) {
  return (await decode(await planningResponse("/v1/status-updates", request), list)).items;
}

export async function listStatusUpdates(
  item: Item,
  page: { limit: number; offset: number },
  request: Request
) {
  const query = new URLSearchParams({ limit: String(page.limit), offset: String(page.offset) });
  return decode(await planningResponse(`${updatesPath(item)}?${query}`, request), list);
}

export async function addStatusUpdate(
  item: Item,
  input: SaveStatusUpdateRequest,
  request: Request
) {
  const body = saveStatusUpdateSchema.parse(input);
  const response = await planningResponse(
    updatesPath(item),
    { ...request, method: "POST", body },
    201
  );
  return (await decode(response, detail)).data;
}

export async function changeStatusUpdate(
  update: StatusUpdateDto,
  input: SaveStatusUpdateRequest,
  request: Request
) {
  const body = saveStatusUpdateSchema.parse(input);
  await planningResponse(updatePath(update), { ...request, method: "PUT", body }, 204);
}

export async function deleteStatusUpdate(update: StatusUpdateDto, request: Request) {
  await planningResponse(updatePath(update), { ...request, method: "DELETE" });
}
