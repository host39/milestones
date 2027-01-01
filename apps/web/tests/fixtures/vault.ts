import { readFile } from "node:fs/promises";
import { readRecordsSchema, spaceRecordsSchema } from "@milestones/contracts";
import type { Page } from "@playwright/test";
import type { SharingPage } from "@rsauth/contracts";
import type { Change, Header, NewVault, RetiredKey, Rotation, Sharing } from "@rsauth/vault";
import init, { DeviceKey } from "../../../../packages/wasm/pkg/rsauth/rsauth_vault_wasm.js";

export const account = "01994860-38b2-7123-8316-78234be12230";

export const user = {
  id: account,
  username: "casey",
  displayName: "Casey Chen",
  role: "administrator",
  pending: false,
  disabled: false,
  createdAt: "2026-03-25T00:00:00Z",
  updatedAt: "2026-03-25T00:00:00Z",
};

type RecordChange = {
  kind: string;
  id: string;
  version: number;
  content: { kid: string; sealed: string };
  removed?: boolean;
};

/** Persist the opaque requests from the real device. Only their public headers are returned. */
class VaultServer {
  publicKey = recipient();
  vault?: Header;
  sharing?: Sharing;
  retired: RetiredKey[] = [];
  records = new Map<string, RecordChange & { seq: number; fileId: null }>();
  seq = 0;
  restoreSeq?: number;
  removedGroup?: { id: string; position: number };
  sent: string[] = [];

  install(input: NewVault | Rotation) {
    const { kid, verifier, scheme, seal, slots, sharing } = input;
    const epoch = input.epoch + Number("retiredSeal" in input);
    if ("retiredSeal" in input && this.vault) {
      this.retired.push({
        kid: this.vault.kid,
        epoch: this.vault.epoch,
        nextKid: kid,
        seal: input.retiredSeal,
        wrap: input.retiredWrap,
      });
    }
    this.vault = { kid, verifier, scheme, seal, epoch, slots };
    const { revision, publicKey, sealed, trust } = sharing;
    this.sharing = { kid, publicKey, sealed, trust, revision: revision + 1 };
  }

  update(input: Change) {
    const current = this.vault;
    if (!current) throw new Error("Missing vault");
    const slots = current.slots.filter(
      (slot) =>
        !input.remove.includes(slot.id) && !input.replace.some((next) => next.id === slot.id)
    );
    this.vault = {
      ...current,
      seal: input.seal,
      epoch: input.epoch + 1,
      slots: [...slots, ...input.add, ...input.replace],
    };
  }

  save({ kind, id, version, content, removed = false }: RecordChange) {
    this.records.set(`${kind} ${id}`, {
      kind,
      id,
      version,
      content,
      removed,
      fileId: null,
      seq: ++this.seq,
    });
  }

  readRecords(id: string, input: unknown) {
    const { spaces } = readRecordsSchema.parse(input);
    const position = spaces.find((space) => space.id === id);
    const rows = [...this.records.values()]
      .filter((row) => position && row.seq > position.after)
      .sort((a, b) => a.seq - b.seq)
      .slice(0, 1000);
    let used = 0;
    const records = [];
    for (const row of rows) {
      used += Buffer.byteLength(row.content.kid) + Buffer.byteLength(row.content.sealed);
      if (used > 4 * 1024 * 1024) break;
      records.push(row);
    }
    const items = records.length ? [spaceRecordsSchema.parse({ spaceId: id, records })] : [];
    return { items, total: items.length };
  }

  loseVault(startedOver: boolean) {
    const vault = this.vault;
    if (!vault) throw new Error("Missing private vault");
    if (startedOver) this.retired.push({ kid: vault.kid, epoch: vault.epoch });
    this.vault = undefined;
    this.sharing = undefined;
    return vault;
  }

  restore() {
    this.records.clear();
    this.restoreSeq = 0;
    this.seq++;
  }
}

/** RSAuth makes a public recipient for the server slot. The fixture never opens the slot. */
async function recipient() {
  const wasm = new URL(
    "../../../../packages/wasm/pkg/rsauth/rsauth_vault_wasm_bg.wasm",
    import.meta.url
  );
  await init({ module_or_path: await readFile(wasm) });
  const key = new DeviceKey();
  const publicKey = key.publicKey();
  key.free();
  return publicKey;
}

export async function encryption(page: Page, server = new VaultServer(), profile = user) {
  await page.route("**/web/api/auth/me", (route) => route.fulfill({ json: { data: profile } }));
  const publicKey = await server.publicKey;
  page.on("request", (request) => server.sent.push(request.postData() ?? ""));
  await page.route("**/web/api/auth/vault/server", (route) =>
    route.fulfill({ json: { data: { publicKey } } })
  );
  await page.route("**/web/api/auth/vault/next", (route) =>
    route.fulfill({ json: { data: { epoch: (server.retired.at(-1)?.epoch ?? 0) + 1 } } })
  );
  await page.route("**/web/api/auth/vault/rotate", (route) => {
    server.install(route.request().postDataJSON());
    return route.fulfill({ status: 204 });
  });
  await page.route("**/web/api/auth/vault", (route) => {
    const req = route.request();
    if (req.method() === "POST") server.install(req.postDataJSON());
    if (req.method() === "PATCH") server.update(req.postDataJSON());
    return server.vault
      ? route.fulfill({ json: { data: server.vault } })
      : route.fulfill({ status: 404, json: { error: "Not found", code: "VAULT_MISSING" } });
  });
  await page.route("**/web/api/auth/vault/retired", (route) =>
    route.fulfill({ json: { items: server.retired } })
  );
  await page.route(
    (url) => url.pathname === "/web/api/auth/sharing/groups",
    (route) => {
      if (route.request().method() !== "GET") return route.fallback();
      if (!server.vault || !server.sharing) {
        return route.fulfill({ status: 404, json: { error: "Not found", code: "VAULT_MISSING" } });
      }
      const since = Number(new URL(route.request().url()).searchParams.get("since"));
      const removed = server.removedGroup;
      const data: SharingPage = {
        history: "01994860-38b2-7123-8316-78234be12241",
        kid: server.vault.kid,
        position: removed?.position ?? 0,
        revision: server.sharing.revision,
        more: false,
        groups: [],
        gone: removed && since < removed.position ? [removed.id] : [],
      };
      return route.fulfill({ json: { data } });
    }
  );
  await page.route("**/web/api/auth/sharing", (route) => {
    if (route.request().method() === "PUT") {
      const { revision, kid, publicKey, sealed, trust } = route.request().postDataJSON();
      server.sharing = { revision: revision + 1, kid, publicKey, sealed, trust };
      return route.fulfill({ json: { data: { revision: revision + 1 } } });
    }
    return route.fulfill({ json: { data: server.sharing } });
  });
  await page.route("**/web/api/v1/sealed/**", (route) => {
    const request = route.request();
    const url = new URL(request.url());
    const path = url.pathname.split("/sealed/")[1];
    const { id, username, displayName } = profile;
    const owner = { id, name: displayName, username };
    const restored = server.restoreSeq !== undefined;
    const space = {
      id,
      owner,
      target: null,
      role: "owner",
      seq: server.seq,
      history: restored ? "01994860-38b2-7123-8316-78234be12244" : id,
      previousHistory: restored ? id : null,
      restoreSeq: server.restoreSeq ?? 0,
      members: [],
    };
    switch (path) {
      case "spaces":
        return route.fulfill({ json: { data: { spaces: [space] } } });
      case "invitations":
        return route.fulfill({ json: { items: [], total: 0 } });
      case "records":
        return route.fulfill({ json: server.readRecords(id, request.postDataJSON()) });
      case "backup-position":
        return route.fulfill({
          json: {
            data: {
              keyId: server.vault?.kid,
              ownedRevision: 1,
              spaces: [{ id, history: space.history, seq: space.seq }],
            },
          },
        });
      case "backup-collisions":
        return route.fulfill({ json: { data: [] } });
      case "changes":
      case "restore": {
        const { archive, changes } = request.postDataJSON();
        for (const row of changes) server.save(row);
        return route.fulfill({
          json: {
            data: {
              spaces:
                archive === "replace" || !changes.length
                  ? []
                  : [{ id, history: space.history, seq: server.seq }],
            },
          },
        });
      }
    }
    return route.abort();
  });
  return server;
}
