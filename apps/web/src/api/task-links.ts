import { type AppLinkDto, appLinkSchema, type TaskDto } from "@milestones/contracts";
import { decode, planningResponse, taskPath } from "@web/api/planning";
import { z } from "zod";

const recurrence = z.strictObject({
  server: z.string(),
  id: z.string(),
  nextOccurrence: z.iso.date().nullable(),
  lastCompletedAt: z.int().nonnegative().nullable(),
  total: z.int().nonnegative(),
});

const taskiesChange = z.strictObject({
  server: z.string(),
  id: z.string(),
  acceptedAt: z.iso.datetime(),
});

const links = z.strictObject({
  items: z.array(appLinkSchema).max(32),
  total: z.number().int(),
  taskiesRecurrence: z.array(recurrence).max(32).optional(),
  taskiesLastChanges: z.array(taskiesChange).max(32).optional(),
});

export async function getTaskLinks(task: TaskDto, signal: AbortSignal, owner?: string) {
  const response = await planningResponse(`${taskPath(task)}/links`, { signal, owner });
  const etag = response.headers.get("ETag");
  const { items, total, taskiesRecurrence, taskiesLastChanges } = await decode(response, links);
  if (!etag || !/^"[1-9][0-9]*"$/.test(etag) || total !== items.length)
    throw new Error("Couldn’t verify the task’s links.");
  return { items, etag, taskiesRecurrence, taskiesLastChanges };
}

export async function changeTaskLink(
  task: TaskDto,
  link: AppLinkDto,
  etag: string,
  action: "link" | "unlink",
  signal: AbortSignal,
  owner?: string
) {
  await planningResponse(
    `${taskPath(task)}/links${action === "unlink" ? "/unlink" : ""}`,
    { method: "POST", body: appLinkSchema.parse(link), ifMatch: etag, signal, owner },
    204
  );
}
