import {
  detailsResponseSchema,
  listResponseSchema,
  type NotificationSettingsDto,
  notificationSchema,
  notificationSettingsSchema,
} from "@milestones/contracts";
import { decode, decodePeople, planningResponse } from "@web/api/planning";

type Request = { owner: string; signal: AbortSignal };

const list = listResponseSchema(notificationSchema);
const settings = detailsResponseSchema(notificationSettingsSchema);
const path = "/v1/notifications";
const settingsPath = "/v1/notification-settings";

export async function listNotifications(
  page: { limit: number; offset: number; unread?: boolean },
  request: Request
) {
  const query = new URLSearchParams({ limit: String(page.limit), offset: String(page.offset) });
  if (page.unread) query.set("unread", "true");
  return decodePeople(await planningResponse(`${path}?${query}`, request), list);
}

export async function markNotification(id: string, read: boolean, request: Request) {
  await planningResponse(
    `${path}/${encodeURIComponent(id)}`,
    { ...request, method: "PATCH", body: { read } },
    204
  );
}

export async function readNotifications(request: Request) {
  await planningResponse(`${path}/read`, { ...request, method: "POST" }, 204);
}

export async function readNotificationSettings(request: Request) {
  return (await decode(await planningResponse(settingsPath, request), settings)).data;
}

export async function saveNotificationSettings(input: NotificationSettingsDto, request: Request) {
  const body = notificationSettingsSchema.parse(input);
  await planningResponse(settingsPath, { ...request, method: "PUT", body }, 204);
}
