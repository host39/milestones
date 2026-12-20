import {
  createGoalRequestSchema,
  createProjectRequestSchema,
  createTaskRequestSchema,
  taskSchema,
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

export const taskChangeInstruction =
  'Return only a JSON object proposing a change to this single task. Allowed fields are "status" (todo, inProgress, or done) and "priority" (low, medium, high, or urgent). Include only the fields that should change, for example {"status":"done"}. Return {} if you cannot propose a supported change.';

const taskChangeSchema = z.strictObject({
  status: taskSchema.shape.status.optional(),
  priority: taskSchema.shape.priority.optional(),
});

export type TaskChangeDraft = z.infer<typeof taskChangeSchema>;

export function draftTaskChange(response: string): TaskChangeDraft | undefined {
  if (new TextEncoder().encode(response).length > 1024) return;
  try {
    const change = taskChangeSchema.parse(JSON.parse(response));
    if (change.status || change.priority) return change;
  } catch {
    return undefined;
  }
}
