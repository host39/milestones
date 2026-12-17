import assert from "node:assert/strict";
import { test } from "node:test";
import { providerChatRequestSchema } from "@milestones/contracts";

test("a single provider turn needs explicit confirmation and no hidden context", () => {
  const turn = {
    model: "local:1",
    destination: "https://example.com/v1",
    prompt: "Hello\nworld",
    sendPrompt: true,
  };
  assert.deepEqual(providerChatRequestSchema.parse(turn), turn);
  for (const change of [
    { sendPrompt: false },
    { prompt: "é".repeat(2049) },
    { prompt: " " },
    { prompt: "bad\0" },
    { messages: [] },
    { tools: [] },
  ]) {
    assert.equal(providerChatRequestSchema.safeParse({ ...turn, ...change }).success, false);
  }
});
