import assert from "node:assert/strict";
import { test } from "node:test";
import {
  backupPasswordRequestSchema,
  backupPreviewSchema,
  backupSchema,
  exportRequestSchema,
} from "@milestones/contracts";

const id = "01994860-38b2-7123-8316-78234be12231";

test("backup options distinguish everything from explicit project selections", () => {
  assert.deepEqual(exportRequestSchema.parse({}), {});
  const selected = { projectIds: [id], includeAttachments: false };
  assert.deepEqual(exportRequestSchema.parse(selected), selected);
  for (const projectIds of [[], null, [id, id], ["invalid"]]) {
    assert.equal(exportRequestSchema.safeParse({ projectIds }).success, false);
  }
  assert.equal(exportRequestSchema.safeParse({ password: "test" }).success, false);
  for (const count of [0, 1, 1024, 1025]) {
    const password = "🔑".repeat(count);
    assert.equal(
      backupPasswordRequestSchema.safeParse({ password }).success,
      count === 1 || count === 1024
    );
  }
});

test("backup status and preview reject inconsistent metadata", () => {
  const ready = {
    id,
    status: "ready",
    sizeBytes: 120,
    requestedAt: "2026-03-25T00:00:00Z",
    selectedProjects: null,
    includeAttachments: true,
  };
  assert.deepEqual(backupSchema.parse(ready), ready);
  for (const change of [
    { id: "../" },
    { sizeBytes: null },
    { status: "queued" },
    { sizeBytes: 2 ** 31 },
    { selectedProjects: 0 },
    { requestedAt: "2026-03-25" },
  ]) {
    assert.equal(backupSchema.safeParse({ ...ready, ...change }).success, false);
  }
  const preview = {
    version: 1,
    createdAt: "2026-03-25T00:00:00Z",
    goals: 1,
    projects: 1,
    tasks: 42,
    subtasks: 6,
    attachments: 1,
  };
  assert.deepEqual(backupPreviewSchema.parse(preview), preview);
  const partial = { ...preview, omissions: [`1 missing (project), first ID ${id}`] };
  assert.deepEqual(backupPreviewSchema.parse(partial), partial);
  for (const change of [
    { omissions: [] },
    { omissions: partial.omissions, replacementToken: "a".repeat(64) },
    { version: 2 },
    { goals: -1 },
    { replacementToken: "REPLACE" },
    { replacementToken: null },
    { tasks: 0.1 },
    { createdAt: "yesterday" },
  ]) {
    assert.equal(backupPreviewSchema.safeParse({ ...preview, ...change }).success, false);
  }
});
