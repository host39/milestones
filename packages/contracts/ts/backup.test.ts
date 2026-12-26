import assert from "node:assert/strict";
import { test } from "node:test";
import {
  backupPasswordRequestSchema,
  backupPreviewSchema,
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

test("backup previews validate archive counts and consent", () => {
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
  const transfer = { ...partial, transferToken: "a".repeat(64) };
  assert.deepEqual(backupPreviewSchema.parse(transfer), transfer);
  for (const change of [
    { omissions: [] },
    { transferToken: null },
    { transferToken: "../../private" },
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
