import assert from "node:assert/strict";
import { test } from "node:test";
import {
  appendIterationsSchema,
  createFieldRequestSchema,
  fieldOptionsSchema,
  fieldSchema,
  fieldValueSchema,
  iterationScheduleSchema,
  patchFieldRequestSchema,
  renameIterationSchema,
  replaceFieldOptionsSchema,
} from "@milestones/contracts";

const id = "01994860-38b2-7123-8316-78234be12251";
test("fields keep large revisions and only numbers accept printable units", () => {
  const input = { title: "Points", type: "number", unit: "pts", order: 0 };
  const field = {
    ...input,
    id,
    projectId: "01994860-38b2-7123-8316-78234be12252",
    revision: "9223372036854775807",
    createdAt: "2026-01-01T00:00:00Z",
    updatedAt: "2026-01-01T00:00:00Z",
  };
  assert.deepEqual(fieldSchema.parse(field), field);
  assert.equal(fieldSchema.safeParse({ ...field, revision: "9223372036854775808" }).success, false);
  assert.deepEqual(createFieldRequestSchema.parse(input), input);
  for (const invalid of [
    { type: "text" },
    { unit: null },
    { unit: " " },
    { unit: "a\nb" },
    { unit: "x".repeat(17) },
    { order: -1 },
    { order: 1.5 },
    { order: 2 ** 32 },
    { type: "checkbox" },
  ])
    assert.equal(createFieldRequestSchema.safeParse({ ...input, ...invalid }).success, false);
  assert.deepEqual(patchFieldRequestSchema.parse({ unit: null }), { unit: null });
  for (const patch of [{}, { type: "date" }, { title: " " }, { revision: "5" }])
    assert.equal(patchFieldRequestSchema.safeParse(patch).success, false);
});

test("typed values validate civil dates, finite numbers, reference IDs and text size", () => {
  for (const [type, value, bad] of [
    ["text", "🚆".repeat(4096), "a".repeat(4097)],
    ["date", "2028-02-29", "2027-02-29"],
    ["number", -0.25, Infinity],
    ["number", 0, "0"],
    ["singleSelect", id, "name"],
    ["iteration", id, 42],
  ]) {
    assert.deepEqual(fieldValueSchema.parse({ type, value }), { type, value });
    assert.equal(fieldValueSchema.safeParse({ type, value: bad }).success, false);
  }
});

test("option replacement distinguishes new options and rejects duplicate IDs and names", () => {
  const fresh = { name: "Next", description: "", color: [0, 55, 255] };
  const saved = { ...fresh, id, name: "Now" };
  const batch = { options: [saved, fresh] };
  assert.deepEqual(replaceFieldOptionsSchema.parse(batch), batch);
  assert.equal(fieldOptionsSchema.safeParse(batch).success, false);
  for (const patch of [
    { id },
    { name: "NOW" },
    { name: " " },
    { description: "x".repeat(257) },
    { color: [-1, 0, 0] },
  ])
    assert.equal(
      replaceFieldOptionsSchema.safeParse({ options: [saved, { ...fresh, ...patch }] }).success,
      false
    );
});

test("iteration batches, renaming and opt-in continuation use bounded days", () => {
  const schedule = { durationDays: 366, breakDays: 365 };
  const batch = { ...schedule, firstDate: "2028-02-29", count: 52 };
  assert.deepEqual(appendIterationsSchema.parse(batch), batch);
  for (const bad of [
    { firstDate: "0000-01-01" },
    { count: 53 },
    { count: 0 },
    { breakDays: 366 },
    { durationDays: 0 },
    { durationDays: 367 },
  ])
    assert.equal(appendIterationsSchema.safeParse({ ...batch, ...bad }).success, false);
  for (const value of [null, schedule])
    assert.deepEqual(iterationScheduleSchema.parse({ schedule: value }), { schedule: value });
  assert.equal(iterationScheduleSchema.safeParse({}).success, false);
  assert.deepEqual(renameIterationSchema.parse({ name: null }), { name: null });
  assert.equal(renameIterationSchema.safeParse({ name: "\t" }).success, false);
});
