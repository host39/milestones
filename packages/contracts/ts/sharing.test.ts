import assert from "node:assert/strict";
import { test } from "node:test";
import {
  invitationSchema,
  inviteMemberSchema,
  memberRoleSchema,
  memberSchema,
  notificationSchema,
  notificationSettingsSchema,
  saveStatusUpdateSchema,
  setAssigneesSchema,
  sharedSchema,
  statusUpdateSchema,
} from "@milestones/contracts";

const id = "018d0000-0000-7000-8000-000000000001";

test("invitations name an account and never hand over ownership", () => {
  assert.deepEqual(inviteMemberSchema.parse({ account: " robin ", role: "editor" }), {
    account: "robin",
    role: "editor",
  });
  for (const input of [
    { account: " ", role: "viewer" },
    { account: "robin", role: "owner" },
    { account: "robin" },
  ])
    assert.equal(inviteMemberSchema.safeParse(input).success, false);
  assert.equal(memberRoleSchema.safeParse({ role: "owner" }).success, false);
});

test("people and invitations expose only their documented fields", () => {
  const member = {
    id,
    name: "Robin",
    username: "robin",
    role: "viewer",
    joined: true,
    inherited: false,
    you: false,
  };
  assert.deepEqual(memberSchema.parse(member), member);
  const contact = { ...member, savedName: "Morgan" };
  assert.deepEqual(memberSchema.parse(contact), contact);
  assert.equal(memberSchema.safeParse({ ...member, email: "robin@example.com" }).success, false);
  const invitation = { id, kind: "goal", title: "Garden", owner: "Casey", role: "editor" };
  assert.deepEqual(invitationSchema.parse(invitation), invitation);
  const offer = { ...invitation, ownerUsername: "casey", savedName: "C" };
  assert.deepEqual(invitationSchema.parse(offer), offer);
  assert.equal(invitationSchema.safeParse({ ...invitation, kind: "task" }).success, false);
});

test("unavailable shared items expose only their membership", () => {
  const item = { id, kind: "project", owner: "Casey", role: "viewer" };
  const shared = { goals: [], projects: [], unavailable: [item] };
  assert.deepEqual(sharedSchema.parse(shared), shared);
  assert.equal(
    sharedSchema.safeParse({ ...shared, unavailable: [{ ...item, title: "Private" }] }).success,
    false
  );
});

test("a task takes up to ten assignees", () => {
  assert.equal(setAssigneesSchema.safeParse({ accountIds: Array(10).fill(id) }).success, true);
  assert.equal(setAssigneesSchema.safeParse({ accountIds: Array(11).fill(id) }).success, false);
  assert.equal(setAssigneesSchema.safeParse({ accountIds: ["casey"] }).success, false);
});

test("notifications say who did what and where, and settings name muted projects", () => {
  const notification = {
    id,
    kind: "mentioned",
    actor: null,
    projectId: id,
    projectTitle: "Garden",
    taskId: id,
    taskTitle: "Water plants",
    read: false,
    createdAt: "2026-12-22T10:00:00Z",
  };
  assert.deepEqual(notificationSchema.parse(notification), notification);
  const notice = { ...notification, actor: "Robin", actorUsername: "robin", savedName: "Morgan" };
  assert.deepEqual(notificationSchema.parse(notice), notice);
  assert.equal(notificationSchema.safeParse({ ...notification, kind: "liked" }).success, false);
  const settings = { assigned: true, mentioned: true, commented: false, mutedProjects: [id] };
  assert.deepEqual(notificationSettingsSchema.parse(settings), settings);
  assert.equal(notificationSettingsSchema.safeParse({ assigned: true }).success, false);
});

test("status updates keep their dates in order and their note short", () => {
  const fields = { state: "atRisk", note: "", start: "2026-12-01", target: "2026-12-24" };
  assert.deepEqual(saveStatusUpdateSchema.parse(fields), fields);
  for (const change of [
    { state: "late" },
    { note: "a".repeat(2001) },
    { start: "2026-12-25" },
    { target: "tomorrow" },
  ])
    assert.equal(saveStatusUpdateSchema.safeParse({ ...fields, ...change }).success, false);
  const update = {
    id,
    kind: "goal",
    itemId: id,
    authorId: id,
    authorName: "Robin",
    ...fields,
    createdAt: "2026-12-22T10:00:00Z",
    editedAt: null,
  };
  assert.deepEqual(statusUpdateSchema.parse(update), update);
});
