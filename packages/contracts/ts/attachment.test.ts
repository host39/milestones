import assert from "node:assert/strict";
import { test } from "node:test";
import { attachmentSchema, patchAttachmentRequestSchema } from "@milestones/contracts";

test("attachments expose a display name and immutable upload metadata", () => {
  const rename = { fileName: "Plan 📋.pdf" };
  const file = {
    ...rename,
    id: "018d0000-0000-7000-8000-000000000001",
    goalId: null,
    projectId: "018d0000-0000-7000-8000-000000000002",
    taskId: "018d0000-0000-7000-8000-000000000003",
    subtaskId: null,
    mediaType: "application/pdf",
    byteSize: 0,
    revision: "1",
    createdAt: "2025-01-01T00:00:00Z",
    updatedAt: "2025-01-01T00:00:00Z",
  };
  assert.deepEqual(attachmentSchema.parse(file), file);
  const goal = { ...file, goalId: file.projectId, projectId: null, taskId: null };
  assert.deepEqual(attachmentSchema.parse(goal), goal);
  for (const change of [{ goalId: null }, { taskId: file.taskId }, { subtaskId: file.taskId }]) {
    assert.equal(attachmentSchema.safeParse({ ...goal, ...change }).success, false);
  }
  assert.equal(attachmentSchema.safeParse({ ...file, goalId: goal.goalId }).success, false);
  assert.deepEqual(patchAttachmentRequestSchema.parse(rename), rename);
  const storedFile = { ...file, fileName: "é".repeat(128) };
  assert.deepEqual(attachmentSchema.parse(storedFile), storedFile);
  for (const change of [{ byteSize: -1 }, { owner: file.taskId }, { revision: 1 }]) {
    assert.equal(attachmentSchema.safeParse({ ...file, ...change }).success, false);
  }
  for (const fileName of ["", " .. ", "a/b", "x\\y", "a:b", "a\r", "a\u202e", "é".repeat(128)]) {
    assert.equal(patchAttachmentRequestSchema.safeParse({ fileName }).success, false);
  }
  for (const body of [{}, [rename.fileName], file, { ...rename, byteSize: 1 }]) {
    assert.equal(patchAttachmentRequestSchema.safeParse(body).success, false);
  }
});
