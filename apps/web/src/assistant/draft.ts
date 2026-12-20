import {
  createGoalRequestSchema,
  createProjectRequestSchema,
  createTaskRequestSchema,
} from "@milestones/contracts";
import { z } from "zod";

export const draftKinds = ["Goal", "Project", "Task"] as const;
export type DraftKind = (typeof draftKinds)[number];

const creationSchemas = {
  Goal: createGoalRequestSchema,
  Project: createProjectRequestSchema,
  Task: createTaskRequestSchema,
};

export function titleInstruction(kind: DraftKind) {
  return `Return only a JSON object like {"title":"One ${kind.toLowerCase()} title"}.`;
}

const draftSchema = z.strictObject({ title: z.string().trim() });

export function draftTitle(response: string, kind: DraftKind = "Task") {
  if (new TextEncoder().encode(response).length > 1024) return;
  try {
    const { title } = draftSchema.parse(JSON.parse(response));
    if (!/[\p{Cc}\u2028\u2029]/u.test(title) && creationSchemas[kind].safeParse({ title }).success)
      return title;
  } catch {
    return undefined;
  }
}

export const filterInstruction =
  'Return only a JSON object like {"query":"status:todo priority:high"}. Use spaces for AND and commas for OR within a field. Use status:todo, status:inprogress, status:done, priority:high, due:<@today, or has:due when they fit.';

const filterSchema = z.strictObject({ query: z.string().trim() });

export function validFilter(query: string) {
  return (
    Boolean(query) &&
    new TextEncoder().encode(query).length <= 1024 &&
    !/[\p{Cc}\u2028\u2029]/u.test(query)
  );
}

export function draftFilter(response: string) {
  if (new TextEncoder().encode(response).length > 1024) return;
  try {
    const { query } = filterSchema.parse(JSON.parse(response));
    if (validFilter(query)) return query;
  } catch {
    return undefined;
  }
}
