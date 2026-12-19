import assert from "node:assert/strict";
import { test } from "node:test";
import {
  createProjectRequestSchema,
  patchProjectRequestSchema,
  projectSchema,
  sharedProjectSchema,
} from "@milestones/contracts";

const project = {
  id: "018d0000-0000-7000-8000-000000000001",
  goalId: null,
  title: "Training",
  description: "",
  icon: "",
  color: [0, 255, 1],
  readme: "# Plan",
  start: "2028-02-29",
  end: null,
  archived: false,
  status: "inProgress",
  revision: "9223372036854775807",
  createdAt: "2025-01-01T00:00:00Z",
  updatedAt: "2025-01-01T00:00:00Z",
};

test("project responses require all fields and a decimal revision", () => {
  assert.deepEqual(projectSchema.parse(project), project);
  for (const change of [
    { status: "in_progress" },
    { goalId: undefined },
    { end: undefined },
    { revision: 1 },
    { owner: "other" },
  ]) {
    assert.equal(projectSchema.safeParse({ ...project, ...change }).success, false);
  }
});

test("shared summaries expose only the approved project fields", () => {
  const { id, title, description, status, start, end } = project;
  const summary = { id, title, description, status, start, end };
  assert.deepEqual(sharedProjectSchema.parse(summary), summary);
  assert.equal(
    sharedProjectSchema.safeParse({ ...summary, readme: project.readme }).success,
    false
  );
  assert.equal(sharedProjectSchema.safeParse({ ...summary, end: "2028-02-28" }).success, false);
});

test("new projects require a title and start with server-defined state", () => {
  assert.deepEqual(createProjectRequestSchema.parse({ title: "Run" }), { title: "Run" });
  for (const input of [
    {},
    { title: " " },
    { title: "Run", status: "open" },
    { title: "Run", archived: false },
  ]) {
    assert.equal(createProjectRequestSchema.safeParse(input).success, false);
  }
});

test("project patches preserve omission and allow explicit clears only for nullable fields", () => {
  for (const patch of [
    { goalId: project.id },
    { goalId: null, color: null, start: null, end: null },
    { status: "inProgress", archived: false },
    { readme: "", color: [255, 0, 1] },
  ]) {
    assert.deepEqual(patchProjectRequestSchema.parse(patch), patch);
  }
  for (const patch of [
    {},
    { readme: undefined },
    { readme: null },
    { status: null },
    { archived: null },
    { icon: null },
    { owner: "x" },
    { goalId: "abc" },
    { color: [256, 0, 1] },
  ]) {
    assert.equal(patchProjectRequestSchema.safeParse(patch).success, false);
  }
});

test("project links require a hyphenated UUID", () => {
  for (const schema of [createProjectRequestSchema, patchProjectRequestSchema]) {
    for (const goalId of [project.id.replaceAll("-", ""), `{${project.id}}`]) {
      assert.equal(schema.safeParse({ title: "Run", goalId }).success, false);
    }
    assert.equal(
      schema.safeParse({ title: "Run", goalId: project.id.toUpperCase() }).success,
      true
    );
    assert.equal(
      schema.safeParse({ title: "Run", goalId: "018d0000-0000-4000-8000-000000000001" }).success,
      true
    );
    assert.equal(
      schema.safeParse({ title: "Run", goalId: "018d0000-0000-0000-1000-000000000001" }).success,
      true
    );
  }
});

test("project dates are inclusive civil dates in the portable year range", () => {
  for (const schema of [createProjectRequestSchema, patchProjectRequestSchema]) {
    assert.equal(
      schema.safeParse({ title: "Run", start: "0001-01-01", end: "9999-12-31" }).success,
      true
    );
    assert.equal(
      schema.safeParse({ title: "Run", start: project.start, end: project.start }).success,
      true
    );
    for (const start of ["0000-01-01", "2027-02-29", "2028-02-29T00:00:00Z", "2028-03-01"]) {
      assert.equal(schema.safeParse({ title: "Run", start, end: project.start }).success, false);
    }
  }
});
