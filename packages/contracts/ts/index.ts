// Zod schemas for the API contracts. The Rust structs in `packages/contracts/src/` are the source
// of truth: `make contracts` regenerates the types in `ts/generated/`, and each schema below must
// satisfy its generated type, so drift fails `make type-check`.

import type { CreateGoalRequest } from "@contracts/generated/CreateGoalRequest";
import type { ErrorResponse } from "@contracts/generated/ErrorResponse";
import type { GoalDto } from "@contracts/generated/GoalDto";
import type { HealthResponse } from "@contracts/generated/HealthResponse";
import type { PatchGoalRequest } from "@contracts/generated/PatchGoalRequest";
import type { ReadyResponse } from "@contracts/generated/ReadyResponse";
import type { RootResponse } from "@contracts/generated/RootResponse";
import { z } from "zod";

export type { CreateGoalRequest } from "@contracts/generated/CreateGoalRequest";
export type { DetailsResponse } from "@contracts/generated/DetailsResponse";
export type { ErrorResponse } from "@contracts/generated/ErrorResponse";
export type { GoalDto } from "@contracts/generated/GoalDto";
export type { HealthResponse } from "@contracts/generated/HealthResponse";
export type { ListResponse } from "@contracts/generated/ListResponse";
export type { PatchGoalRequest } from "@contracts/generated/PatchGoalRequest";
export type { ReadyResponse } from "@contracts/generated/ReadyResponse";
export type { RootResponse } from "@contracts/generated/RootResponse";

export const REQUEST_ID_HEADER = "X-Request-Id";

export const rootResponseSchema = z.object({
  status: z.string(),
  environment: z.string(),
}) satisfies z.ZodType<RootResponse>;

export const healthResponseSchema = z.object({
  status: z.string(),
}) satisfies z.ZodType<HealthResponse>;

export const readyResponseSchema = z.object({
  status: z.string(),
  database: z.string(),
}) satisfies z.ZodType<ReadyResponse>;

export const errorResponseSchema = z.object({
  error: z.string(),
  code: z.string().optional(),
  field: z.string().optional(),
  details: z.record(z.string(), z.json()).optional(),
  requestId: z.string().optional(),
}) satisfies z.ZodType<ErrorResponse>;

/** `{ items, total }` list envelope around `item`. */
export function listResponseSchema<T extends z.ZodType>(item: T) {
  return z.object({
    items: z.array(item),
    total: z.number().int().nonnegative(),
  });
}

/** `{ data }` details envelope around `data`. Pass `schema.nullable()` when absence is valid. */
export function detailsResponseSchema<T extends z.ZodType>(data: T) {
  return z.object({ data });
}

const text = z.string().refine((value) => !value.includes("\0"));
const channel = z.int().min(0).max(255);
const goalFields = z.strictObject({
  title: text.refine((value) => {
    // Count Unicode code points after Rust's White_Space trim.
    const points = Array.from(value);
    const content = (point: string) => /\P{White_Space}/u.test(point);
    const first = points.findIndex(content);
    return first >= 0 && points.length - first - points.reverse().findIndex(content) <= 160;
  }),
  description: text,
  icon: text,
  color: z.tuple([channel, channel, channel]).nullable(),
  order: z.uint32(),
});

export const goalSchema = goalFields.extend({
  id: z.uuidv7(),
  revision: z
    .string()
    .regex(/^[1-9][0-9]{0,18}$/)
    .refine((value) => value.length < 19 || value <= "9223372036854775807"),
  createdAt: z.iso.datetime(),
  updatedAt: z.iso.datetime(),
}) satisfies z.ZodType<GoalDto>;

export const createGoalRequestSchema = goalFields.partial({
  description: true,
  icon: true,
  color: true,
  order: true,
}) satisfies z.ZodType<CreateGoalRequest>;

export const patchGoalRequestSchema = goalFields
  .partial()
  .refine((patch) =>
    Object.values(patch).some((value) => value !== undefined)
  ) satisfies z.ZodType<PatchGoalRequest>;
