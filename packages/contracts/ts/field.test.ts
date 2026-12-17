import assert from "node:assert/strict";
import { test } from "node:test";
import {
  appendIterationsSchema,
  convertFieldRequestSchema,
  createFieldRequestSchema,
  deleteFieldRequestSchema,
  fieldImpactSchema,
  fieldOptionsSchema,
  fieldSchema,
  fieldValueSchema,
  iterationScheduleSchema,
  iterationSchema,
  patchFieldRequestSchema,
  replaceFieldOptionsSchema,
  updateIterationSchema,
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

test("field impact preserves safe counts and exact, unique task revisions", () => {
  const task = { id, revision: "9223372036854775807" };
  const impact = { taskCount: 1, conversionTasks: [task] };
  assert.deepEqual(fieldImpactSchema.parse(impact), impact);
  assert.deepEqual(fieldImpactSchema.parse({ taskCount: 0, conversionTasks: [] }), {
    taskCount: 0,
    conversionTasks: [],
  });
  assert.deepEqual(deleteFieldRequestSchema.parse({ taskCount: 0 }), { taskCount: 0 });
  for (const taskCount of [-1, 0.5, Number.MAX_SAFE_INTEGER + 1])
    assert.equal(deleteFieldRequestSchema.safeParse({ taskCount }).success, false);
  assert.equal(fieldImpactSchema.safeParse({ ...impact, taskCount: 2 }).success, false);
  assert.equal(
    convertFieldRequestSchema.safeParse({
      type: "singleSelect",
      tasks: [task, { ...task, id: id.toUpperCase() }],
    }).success,
    false
  );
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

test("iteration batches and opt-in continuation use bounded days", () => {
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
});

test("iteration edits require a nullable name and a bounded duration only", () => {
  const edit = { name: null, durationDays: 1 };
  assert.deepEqual(updateIterationSchema.parse(edit), edit);
  for (const bad of [
    { name: null },
    { durationDays: 1 },
    { ...edit, name: "\t" },
    { ...edit, durationDays: 0 },
    { ...edit, durationDays: 367 },
    { ...edit, durationDays: 1.2 },
    { ...edit, firstDate: "2028-02-29" },
  ])
    assert.equal(updateIterationSchema.safeParse(bad).success, false);
});

test("saved iteration dates must cover the inclusive duration", () => {
  const cycle = {
    id,
    ordinal: 1,
    firstDate: "2028-02-28",
    lastDate: "2028-03-01",
    name: null,
    durationDays: 3,
  };
  assert.deepEqual(iterationSchema.parse(cycle), cycle);
  assert.equal(iterationSchema.safeParse({ ...cycle, durationDays: 2 }).success, false);
});
