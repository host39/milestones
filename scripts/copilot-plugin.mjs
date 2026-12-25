// Merely listing the plugin's tools must not touch the user's account or secret store.
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import path from "node:path";

const folder = process.argv[2];
const file = "milestones.wasm";
const bytes = readFileSync(path.join(folder, file));
if (bytes.length > 4 * 1024 * 1024)
  throw new Error("Milestones exceeds Copilot's 4 MiB plugin limit.");

let answer;
const unavailable = () => {
  throw new Error("Listing tools cannot use the Copilot host.");
};
const { instance } = await WebAssembly.instantiate(bytes, {
  copilot: {
    send(pointer, length) {
      const data = new Uint8Array(instance.exports.memory.buffer, pointer, length);
      answer = JSON.parse(new TextDecoder().decode(data));
    },
    request: unavailable,
    now: unavailable,
    random: unavailable,
  },
});
function ask(method, params) {
  answer = undefined;
  const request = new TextEncoder().encode(
    JSON.stringify({ jsonrpc: "2.0", id: 1, method, params })
  );
  const pointer = instance.exports.copilot_allocate(request.length);
  new Uint8Array(instance.exports.memory.buffer, pointer, request.length).set(request);
  instance.exports.copilot_receive(pointer, request.length);
  if (!answer) throw new Error("The module did not answer the request synchronously.");
  return answer;
}

const tools = ask("tools/list").result.tools;
if (!tools.length || tools.some((tool) => tool.annotations?.readOnlyHint !== true))
  throw new Error("Milestones publishes read-only tools.");
const refused = ask("tools/call", { name: "create_project", arguments: {} });
if (!refused.error && refused.result?.isError !== true)
  throw new Error("Milestones accepted a writing tool.");

const cargo = readFileSync(path.resolve(import.meta.dirname, "../Cargo.toml"), "utf8");
const version = /^version = "([^"]+)"$/m.exec(cargo)[1];
const manifest = {
  schemaVersion: 1,
  name: "Milestones",
  plugins: [
    {
      id: "milestones",
      name: "Milestones (Read Only)",
      type: "wasm",
      description: "Read Milestones projects, task details and planning views on your device.",
      version,
      path: file,
      sha256: createHash("sha256").update(bytes).digest("hex"),
      size: bytes.length,
      address: "The HTTPS address of your Milestones server",
      secrets: [
        { name: "username", label: "Username" },
        { name: "password", label: "Password, used once to sign in", optional: true },
        { name: "passphrase", label: "Vault passphrase or recovery key", optional: true },
      ],
      tools,
    },
  ],
};
writeFileSync(path.join(folder, "copilot-plugins.json"), `${JSON.stringify(manifest, null, 2)}\n`);
