import assert from "node:assert/strict";
import { test } from "node:test";
import { createTaskRequestSchema, patchTaskRequestSchema, taskSchema } from "@milestones/contracts";

const task = {
  id: "018d0000-0000-7000-8000-000000000001",
  projectId: "018d0000-0000-7000-8000-000000000002",
  parentTaskId: null,
  title: "Plant",
  description: "",
  priority: "medium",
  order: 0,
  estimate: 3.25,
  trackedMinutes: null,
  start: null,
  end: "2028-02-29",
  status: "todo",
  revision: "9223372036854775807",
  createdAt: "2025-01-01T00:00:00Z",
  updatedAt: "2025-01-01T00:00:00Z",
};

test("tasks require scope, planning fields and a lossless revision", () => {
  assert.deepEqual(taskSchema.parse(task), task);
  for (const change of [
    { projectId: null },
    { parentTaskId: undefined },
    { estimate: undefined },
    { trackedMinutes: undefined },
    { revision: 1 },
    { status: "completed" },
    { ownerId: "x" },
  ]) {
    assert.equal(taskSchema.safeParse({ ...task, ...change }).success, false);
  }
});

test("new tasks require a title and start in todo", () => {
  assert.deepEqual(createTaskRequestSchema.parse({ title: "Plant" }), { title: "Plant" });
  for (const input of [{}, { title: " " }, { title: "Plant", status: "todo" }]) {
    assert.equal(createTaskRequestSchema.safeParse(input).success, false);
  }
});

test("task requests validate planning fields and exclude server-owned state", () => {
  for (const schema of [createTaskRequestSchema, patchTaskRequestSchema]) {
    for (const invalid of [
      { projectId: task.projectId },
      { parentTaskId: null },
      { revision: "1" },
      { priority: "critical" },
      { order: 4294967296 },
      { trackedMinutes: 0.5 },
      { estimate: -1 },
      { estimate: 100_000.1 },
      { start: "2027-02-29" },
      { start: "2028-03-01", end: task.end },
    ]) {
      assert.equal(schema.safeParse({ title: "Plant", ...invalid }).success, false);
    }
  }
});

test("task patches distinguish omission, explicit clears and zero values", () => {
  for (const patch of [
    { start: null, end: null, estimate: null, trackedMinutes: null },
    { status: "inProgress", priority: "urgent", order: 4294967295 },
    { estimate: 0, trackedMinutes: 0, order: 0 },
  ]) {
    assert.deepEqual(patchTaskRequestSchema.parse(patch), patch);
  }
  for (const patch of [
    {},
    { title: null },
    { priority: null },
    { order: null },
    { status: null },
  ]) {
    assert.equal(patchTaskRequestSchema.safeParse(patch).success, false);
  }
});
