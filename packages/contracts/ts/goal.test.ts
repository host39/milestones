import assert from "node:assert/strict";
import { test } from "node:test";
import { createGoalRequestSchema, goalSchema, patchGoalRequestSchema } from "@milestones/contracts";

const goal = {
  id: "018d0000-0000-7000-8000-000000000001",
  title: "Goal",
  description: "",
  icon: "",
  color: null,
  order: 4_294_967_295,
  revision: "9223372036854775807",
  createdAt: "2025-01-01T00:00:00Z",
  updatedAt: "2025-01-01T00:00:00Z",
};

test("goal patches distinguish omitted, cleared, and set colors", () => {
  assert.deepEqual(patchGoalRequestSchema.parse({ order: 0 }), { order: 0 });
  assert.deepEqual(patchGoalRequestSchema.parse({ color: null }), {
    color: null,
  });
  assert.deepEqual(patchGoalRequestSchema.parse({ color: [0, 255, 1] }), {
    color: [0, 255, 1],
  });
});

test("goal patches reject empty and unknown fields", () => {
  assert.equal(patchGoalRequestSchema.safeParse({}).success, false);
  assert.equal(patchGoalRequestSchema.safeParse({ order: undefined }).success, false);
  assert.equal(patchGoalRequestSchema.safeParse({ order: 0, revision: "1" }).success, false);
});

test("goal title length counts Unicode characters after trimming", () => {
  const title = `\u0085${"🌱".repeat(160)}\u2003`;
  for (const schema of [createGoalRequestSchema, patchGoalRequestSchema]) {
    assert.deepEqual(schema.parse({ title }), { title });
    assert.equal(schema.safeParse({ title: "🌱".repeat(161) }).success, false);
    assert.equal(schema.safeParse({ title: "\u0085\u2003" }).success, false);
  }
});

test("goal order accepts the full unsigned 32-bit range", () => {
  const request = { title: goal.title, order: goal.order };
  for (const [schema, input] of [
    [goalSchema, goal],
    [createGoalRequestSchema, request],
    [patchGoalRequestSchema, request],
  ] as const) {
    assert.equal(schema.parse(input).order, goal.order);
    assert.equal(schema.safeParse({ ...input, order: 0 }).success, true);
    assert.equal(schema.safeParse({ ...input, order: -1 }).success, false);
    assert.equal(schema.safeParse({ ...input, order: goal.order + 1 }).success, false);
  }
});

test("goal revisions preserve the largest signed 64-bit value as text", () => {
  assert.equal(goalSchema.parse(goal).revision, "9223372036854775807");
  assert.equal(goalSchema.safeParse({ ...goal, revision: "9223372036854775808" }).success, false);
  assert.equal(goalSchema.safeParse({ ...goal, revision: 1 }).success, false);
});
