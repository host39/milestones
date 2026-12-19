import assert from "node:assert/strict";
import { test } from "node:test";
import { providerChatRequestSchema, providerSchema } from "@milestones/contracts";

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

test("file-configured Anthropic metadata contains no credentials", () => {
  const metadata = {
    provider: "anthropic",
    model: "claude-sonnet-test",
    destination: "https://example.com/v1",
  };
  assert.deepEqual(providerSchema.parse(metadata), metadata);
  assert.equal(
    providerSchema.safeParse({ ...metadata, apiKey: "sample-test-credential" }).success,
    false
  );
});
