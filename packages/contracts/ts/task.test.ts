import assert from "node:assert/strict";
import { test } from "node:test";
import {
  createTaskRequestSchema,
  patchTaskRequestSchema,
  patchTasksRequestSchema,
  taskSchema,
} from "@milestones/contracts";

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
  assignees: ["018d0000-0000-7000-8000-000000000003"],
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
    { assignees: undefined },
    { assignees: ["casey"] },
    { ownerId: "x" },
  ]) {
    assert.equal(taskSchema.safeParse({ ...task, ...change }).success, false);
  }
});

test("new tasks require a title and accept an optional initial status", () => {
  assert.deepEqual(createTaskRequestSchema.parse({ title: "Plant" }), { title: "Plant" });
  for (const status of ["todo", "inProgress", "done"]) {
    const input = { title: "Plant", status };
    assert.deepEqual(createTaskRequestSchema.parse(input), input);
  }
  for (const input of [
    {},
    { title: " " },
    { title: "Plant", status: "completed" },
    { title: "Plant", status: null },
  ]) {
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

test("new task descriptions count UTF-8 bytes while older descriptions remain readable", () => {
  const description = `${"Café\n".repeat(10_922)}éé`;
  assert.equal(new TextEncoder().encode(description).byteLength, 64 * 1024);
  const oldDescription = `${description}.`;
  for (const schema of [createTaskRequestSchema, patchTaskRequestSchema]) {
    assert.equal(schema.parse({ title: task.title, description }).description, description);
    assert.equal(
      schema.safeParse({ title: task.title, description: oldDescription }).success,
      false
    );
  }
  assert.equal(
    taskSchema.parse({ ...task, description: oldDescription }).description,
    oldDescription
  );
  assert.deepEqual(patchTaskRequestSchema.parse({ priority: "high" }), { priority: "high" });
});

test("bulk changes require distinct, versioned tasks and a shared status or priority", () => {
  const items = Array.from({ length: 50 }, (_, i) => ({
    id: task.id.slice(0, -2) + i.toString(16).padStart(2, "0"),
    revision: task.revision,
  }));
  for (const changes of [
    { status: "done" },
    { priority: "high" },
    { status: "todo", priority: "low" },
  ]) {
    const input = { items, ...changes };
    assert.deepEqual(patchTasksRequestSchema.parse(input), input);
  }
  const first = items[0];
  for (const invalid of [
    [],
    [...items, { ...first, id: task.projectId }],
    [first, { ...first, revision: "2" }],
    [first, { ...first, id: first.id.toUpperCase() }],
    [{ ...first, id: "other" }],
    [{ ...first, revision: 2 }],
    [{ ...first, revision: "0" }],
    [{ ...first, revision: "9223372036854775808" }],
    [{ ...first, status: "todo" }],
  ])
    assert.equal(
      patchTasksRequestSchema.safeParse({ items: invalid, priority: "low" }).success,
      false
    );
  for (const changes of [
    {},
    { status: undefined },
    { priority: null },
    { priority: "top" },
    { status: "open" },
    { priority: "low", title: "Unexpected" },
  ]) {
    assert.equal(patchTasksRequestSchema.safeParse({ items, ...changes }).success, false);
  }
});
