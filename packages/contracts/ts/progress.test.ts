import assert from "node:assert/strict";
import { test } from "node:test";
import {
  detailsResponseSchema,
  progressSchema,
  projectCountsSchema,
  weightedProgressSchema,
} from "@milestones/contracts";

test("counts are nonnegative safe integers", () => {
  const counts = { open: Number.MAX_SAFE_INTEGER, inProgress: 2, completed: 0 };
  assert.deepEqual(projectCountsSchema.parse(counts), counts);
  assert.ok(progressSchema.safeParse({ done: 0, total: 0 }).success);
  assert.ok(!progressSchema.safeParse({ done: 2, total: 1 }).success);
  for (const invalid of [-1, 1.5, Number.MAX_SAFE_INTEGER + 1, "1"]) {
    assert.ok(!projectCountsSchema.safeParse({ ...counts, open: invalid }).success);
    assert.ok(!progressSchema.safeParse({ done: 0, total: invalid }).success);
  }
});

test("weighted progress requires a positive total or explicit null", () => {
  const response = detailsResponseSchema(weightedProgressSchema.nullable());
  const data = { donePoints: 0.5, totalPoints: 2, fraction: 0.25 };
  assert.deepEqual(response.parse({ data }), { data });
  assert.deepEqual(response.parse({ data: null }), { data: null });
  assert.ok(!response.safeParse({}).success);
  for (const changes of [{ totalPoints: 0 }, { donePoints: 3 }, { fraction: 1.1 }]) {
    assert.ok(!response.safeParse({ data: { ...data, ...changes } }).success);
  }
});
