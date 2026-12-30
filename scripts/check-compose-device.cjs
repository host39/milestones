const { readFileSync } = require("node:fs");
const { join } = require("node:path");
const { isDeepStrictEqual } = require("node:util");
const { pathToFileURL } = require("node:url");

// The same interface the browser worker uses for transport and sealed local snapshots.
async function openDevice({ directory, baseUrl, token, account, state }) {
  const { default: load, Device } = await import(
    pathToFileURL(join(directory, "milestones_wasm.mjs")).href
  );
  await load({ module_or_path: readFileSync(join(directory, "milestones_wasm_bg.wasm")) });
  let cache;
  const host = {
    async send(method, path, body) {
      const headers = { Authorization: `Bearer ${token}` };
      if (typeof body === "string") headers["Content-Type"] = "application/json";
      if (body instanceof Uint8Array) headers["Content-Type"] = "application/octet-stream";
      const response = await fetch(new URL(path, baseUrl), {
        method,
        headers,
        body,
        signal: AbortSignal.timeout(10_000),
      });
      return [
        response.status,
        JSON.stringify([...response.headers]),
        new Uint8Array(await response.arrayBuffer()),
      ];
    },
    bindCache(identity) {
      cache = state.copies[identity] ??= {};
    },
    async remember(seen) {
      state.seen = seen;
      return true;
    },
    async kept(space) {
      return JSON.stringify(cache[space] ?? []);
    },
    async keep(space, after, incoming) {
      const previous = cache[space] ?? [];
      if (after !== "0" && String(previous.at(-1)?.seq) !== after) return false;
      const key = (row) => `${row.kind}/${row.id}`;
      const prior = after === "0" ? [] : previous;
      const records = new Map(prior.map((row) => [key(row), row]));
      for (const row of JSON.parse(incoming)) records.set(key(row), row);
      cache[space] = [...records.values()].sort((first, second) => first.seq - second.seq);
      return true;
    },
    async dropKept(space) {
      delete cache[space];
    },
    async forgetReviewed(space, reviewed) {
      if (!isDeepStrictEqual(cache[space] ?? [], JSON.parse(reviewed))) return false;
      delete cache[space];
      return true;
    },
  };
  return Device.open(host, JSON.stringify(account), undefined, undefined, state.seen, false);
}

module.exports = { openDevice };
