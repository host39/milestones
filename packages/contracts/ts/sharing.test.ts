import assert from "node:assert/strict";
import { test } from "node:test";
import {
  invitationSchema,
  inviteMemberSchema,
  memberRoleSchema,
  memberSchema,
  setAssigneesSchema,
  sharedSchema,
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
  assert.equal(memberSchema.safeParse({ ...member, email: "robin@example.com" }).success, false);
  const invitation = { id, kind: "goal", title: "Garden", owner: "Casey", role: "editor" };
  assert.deepEqual(invitationSchema.parse(invitation), invitation);
  assert.equal(invitationSchema.safeParse({ ...invitation, kind: "task" }).success, false);
  assert.deepEqual(sharedSchema.parse({ goals: [], projects: [] }), { goals: [], projects: [] });
});

test("a task takes up to ten assignees", () => {
  assert.equal(setAssigneesSchema.safeParse({ accountIds: Array(10).fill(id) }).success, true);
  assert.equal(setAssigneesSchema.safeParse({ accountIds: Array(11).fill(id) }).success, false);
  assert.equal(setAssigneesSchema.safeParse({ accountIds: ["casey"] }).success, false);
});
