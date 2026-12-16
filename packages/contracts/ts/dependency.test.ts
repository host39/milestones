import assert from "node:assert/strict";
import { test } from "node:test";
import { dependencyRequestSchema, dependencySchema } from "@milestones/contracts";

const projectId = "018d0000-0000-7000-8000-000000000001";
const taskId = "018d0000-0000-7000-8000-000000000002";
const subtaskId = "018d0000-0000-7000-8000-000000000003";
const project = { kind: "project", projectId };
const task = { kind: "task", projectId, taskId };
const subtask = { kind: "subtask", projectId, taskId, subtaskId };

test("dependency writes require two complete, unambiguous paths", () => {
  for (const blocker of [project, task, subtask]) {
    const body = { blocker, blocked: blocker === project ? task : project };
    assert.deepEqual(dependencyRequestSchema.parse(body), body);
  }
  const request = { blocker: task, blocked: subtask };
  for (const change of [
    { blocker: undefined },
    { blocked: undefined },
    { blocked: null },
    { blocker: ["project", projectId] },
    { blocker: { ...project, kind: "goal" } },
    { blocked: { ...project, taskId } },
    { blocker: { ...task, projectId: undefined } },
    { blocked: { ...subtask, taskId: null } },
    { blocked: { ...subtask, subtaskId: subtaskId.replaceAll("-", "") } },
    { owner: projectId },
    { revision: "1" },
  ]) {
    assert.equal(dependencyRequestSchema.safeParse({ ...request, ...change }).success, false);
  }
});

test("dependency responses contain directed identities and a decimal revision", () => {
  const edge = {
    id: "018d0000-0000-7000-8000-000000000004",
    blocker: { kind: "task", id: taskId },
    blocked: { kind: "subtask", id: subtaskId },
    revision: "9223372036854775807",
    createdAt: "2025-01-01T00:00:00Z",
    updatedAt: "2025-01-01T00:00:00Z",
  };
  assert.deepEqual(dependencySchema.parse(edge), edge);
  for (const change of [
    { revision: 1 },
    { blocker: task },
    { blocked: { ...edge.blocked, projectId } },
    { blocked: { kind: "goal", id: projectId } },
    { owner: taskId },
  ]) {
    assert.equal(dependencySchema.safeParse({ ...edge, ...change }).success, false);
  }
});
