import assert from "node:assert/strict";
import { test } from "node:test";
import { mcpActionSchema, mcpSettingsSchema, mcpUndoSchema } from "@milestones/contracts";

const id = "018d0000-0000-7000-8000-000000000001";

test("a selection names distinct projects and only null means all", () => {
  const settings = { enabled: true, allowDestructive: false };
  for (const projectIds of [null, [id]]) {
    assert.ok(mcpSettingsSchema.safeParse({ ...settings, projectIds }).success);
  }
  for (const projectIds of [undefined, [], [id, id], ["x"]]) {
    assert.ok(!mcpSettingsSchema.safeParse({ ...settings, projectIds }).success);
  }
});

test("a change may lack a record", () => {
  const action = {
    id,
    tokenId: id,
    recordId: null,
    tool: "create_goal",
    outcome: "failed",
    occurredAt: "2027-01-01T00:00:00.123456Z",
    canUndo: false,
    undoneAt: null,
  };
  assert.ok(mcpActionSchema.safeParse(action).success);
  assert.ok(!mcpActionSchema.safeParse({ ...action, outcome: "undone" }).success);
  assert.ok(mcpUndoSchema.safeParse({ skipped: 0 }).success);
});
