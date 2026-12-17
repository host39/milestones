import assert from "node:assert/strict";
import { test } from "node:test";
import { appLinkSchema } from "@milestones/contracts";

const link = { app: "habits", server: "https://peer.example/base", id: " Visit/日?1 " };

test("passive references preserve exact server paths and opaque IDs", () => {
  assert.deepEqual(appLinkSchema.parse(link), link);
  for (const server of ["http://[::1]:3000", "http://127.0.0.1", "http://localhost/dev"]) {
    assert.ok(appLinkSchema.safeParse({ ...link, server, id: "🌱".repeat(200) }).success);
  }
});

test("passive IDs must be valid Unicode", () => {
  for (const id of ["left\uD800right", "left\uDC00right"]) {
    assert.ok(!appLinkSchema.safeParse({ ...link, id }).success);
  }
  const paired = { ...link, id: "left\uD83C\uDF31right" };
  assert.deepEqual(appLinkSchema.parse(paired), paired);
});

test("passive references reject ambiguous identity and extra data", () => {
  for (const server of [
    "https://peer.example/",
    "https://peer.example?",
    "https://peer.example#",
    "https://secret@peer.example",
    "https://PEER.example",
    "http://peer.example",
    "invalid",
  ]) {
    assert.ok(!appLinkSchema.safeParse({ ...link, server }).success);
  }
  for (const extra of [
    { app: "other" },
    { id: " " },
    { id: "a\nb" },
    { id: "🌱".repeat(201) },
    { owner: "secret" },
  ]) {
    assert.ok(!appLinkSchema.safeParse({ ...link, ...extra }).success);
  }
});
