import assert from "node:assert/strict";
import { test } from "node:test";
import { numberStatsSchema, viewAggregatesSchema } from "@milestones/contracts";

test("aggregates distinguish zero from unset and require typed group keys", () => {
  const empty = { taskCount: 1, valueCount: 0, sum: 0, min: null, max: null, average: null };
  const zero = { ...empty, valueCount: 1, min: 0, max: 0, average: 0 };
  const data = {
    overall: { ...zero, taskCount: 2 },
    groups: [
      { kind: "status", status: "todo", stats: empty },
      { kind: "status", status: "done", stats: zero },
    ],
  };
  assert.deepEqual(viewAggregatesSchema.parse(data), data);
  for (const change of [
    { sum: Infinity },
    { valueCount: 2 },
    { min: null },
    { average: undefined },
    { taskCount: 2 ** 53 },
  ]) {
    assert.ok(!numberStatsSchema.safeParse({ ...zero, ...change }).success);
  }
  assert.ok(
    !viewAggregatesSchema.safeParse({
      ...data,
      groups: [{ kind: "priority", priority: "todo", stats: empty }],
    }).success
  );
});
