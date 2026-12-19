import { createTaskRequestSchema } from "@milestones/contracts";
import { z } from "zod";

export const titleInstruction = 'Return only a JSON object like {"title":"One task title"}.';

const draftSchema = z.strictObject({ title: z.string().trim() });

export function draftTitle(response: string) {
  if (new TextEncoder().encode(response).length > 1024) return;
  try {
    const { title } = draftSchema.parse(JSON.parse(response));
    if (
      !/[\p{Cc}\u2028\u2029]/u.test(title) &&
      createTaskRequestSchema.safeParse({ title }).success
    )
      return title;
  } catch {
    return undefined;
  }
}
