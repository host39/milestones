import assert from "node:assert/strict";
import { test } from "node:test";
import {
  assignLabelRequestSchema,
  createLabelRequestSchema,
  labelAssignmentSchema,
  labelSchema,
  patchLabelRequestSchema,
} from "@milestones/contracts";

const fields = { name: "Review", color: [0, 30, 255] };
const id = "018d0000-0000-7000-8000-000000000001";

test("label creation requires a name and an RGB triple", () => {
  const nil = "00000000-0000-0000-0000-000000000000";
  for (const body of [
    fields,
    { ...fields, projectId: nil },
    { ...fields, projectId: id },
    { ...fields, projectId: null },
  ]) {
    assert.deepEqual(createLabelRequestSchema.parse(body), body);
  }
  for (const change of [
    { name: undefined },
    { name: "　" },
    { name: "bad\n" },
    { color: undefined },
    { color: null },
    { color: [0, 1] },
    { color: [0, 1, 256] },
    { description: null },
    { projectId: "bad" },
    { owner: id },
  ]) {
    assert.equal(createLabelRequestSchema.safeParse({ ...fields, ...change }).success, false);
  }
});

test("label patches require changes and preserve scope", () => {
  assert.deepEqual(patchLabelRequestSchema.parse({ description: "" }), { description: "" });
  for (const body of [
    {},
    { projectId: id },
    { color: null },
    { name: null },
    { description: null },
  ]) {
    assert.equal(patchLabelRequestSchema.safeParse(body).success, false);
  }
});

test("labels always return scope and a decimal revision", () => {
  const label = {
    ...fields,
    id,
    description: "",
    revision: "1",
    createdAt: "2025-01-01T00:00:00Z",
    updatedAt: "2025-01-01T00:00:00Z",
  };
  assert.equal(labelSchema.safeParse(label).success, false);
  for (const projectId of [null, id]) {
    assert.deepEqual(labelSchema.parse({ ...label, projectId }), { ...label, projectId });
    assert.equal(labelSchema.safeParse({ ...label, projectId, revision: 1 }).success, false);
  }
});

test("assignments accept only a label ID and return the complete work path", () => {
  const request = { labelId: id };
  assert.deepEqual(assignLabelRequestSchema.parse(request), request);
  for (const body of [{}, { labelId: null }, { labelId: "bad" }, { ...request, owner: id }]) {
    assert.equal(assignLabelRequestSchema.safeParse(body).success, false);
  }
  const link = {
    ...request,
    id,
    projectId: id,
    taskId: id,
    revision: "1",
    createdAt: "2025-01-01T00:00:00Z",
    updatedAt: "2025-01-01T00:00:00Z",
  };
  assert.equal(labelAssignmentSchema.safeParse(link).success, false);
  for (const subtaskId of [null, id]) {
    const item = { ...link, subtaskId };
    assert.deepEqual(labelAssignmentSchema.parse(item), item);
    assert.equal(labelAssignmentSchema.safeParse({ ...item, revision: 1 }).success, false);
  }
});
