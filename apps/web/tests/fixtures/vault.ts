import { randomUUID } from "node:crypto";
import { readFile } from "node:fs/promises";
import type { SealedRecordDto } from "@contracts/generated/SealedRecordDto";
import { readRecordsSchema, spaceRecordsSchema } from "@milestones/contracts";
import type { Page } from "@playwright/test";
import type {
  SharingChangesRequest,
  SharingGroup,
  SharingOwnSlot,
  SharingPage,
  VaultOwnSlot,
} from "@rsauth/contracts";
import type { Change, Header, NewVault, RetiredKey, Rotation, Sharing } from "@rsauth/vault";
import { z } from "zod";
import init, { DeviceKey } from "../../../../packages/wasm/pkg/rsauth/rsauth_vault_wasm.js";

export const account = "01994860-38b2-7123-8316-78234be12230";
const groupHistory = "01994860-38b2-7123-8316-78234be12241";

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

type RecordChange = Omit<SealedRecordDto, "seq" | "removed"> & {
  spaceId: string;
  removed?: boolean;
};

const privateGroupEdits = z
  .strictObject({
    proof: z.base64url(),
    groups: z
      .array(
        z.strictObject({
          id: z.uuid(),
          new: z.boolean(),
          headers: z.tuple([]).optional(),
          grants: z.tuple([]).optional(),
          past: z.strictObject({ kid: z.base64url(), wrap: z.base64url() }).optional(),
          slot: z.base64url().optional(),
          own: z.strictObject({
            kid: z.base64url(),
            sealed: z.base64url(),
            parent: z.uuid().optional(),
          }),
        })
      )
      .max(2000)
      .optional(),
    delete: z.array(z.uuid()).max(2000).optional(),
    trust: z.strictObject({ revision: z.number().int().min(0), sealed: z.base64url() }).optional(),
  })
  .refine(({ groups, delete: removed }) => {
    const count = (groups?.length ?? 0) + (removed?.length ?? 0);
    return count >= 1 && count <= 2000;
  }) satisfies z.ZodType<SharingChangesRequest>;

type StoredRecord = SealedRecordDto & { spaceId: string };
type Position = { id: string; history: string; seq: number };
type Placement = {
  target: { kind: "goal" | "project"; id: string; goalId: string | null };
  history: string;
};
type Space = Placement & { seq: number; previousHistory: string | null; restoreSeq: number };
type Save = {
  archive?: "merge" | "replace";
  changes: RecordChange[];
  sharing?: { groups?: unknown; spaces?: Placement[]; ended?: Position[] };
};
type VaultRotation = Omit<Rotation, "own"> & { own?: VaultOwnSlot[] };
type GroupEntry = { group: SharingGroup; position: number };
type Checkpoint = {
  seq: number;
  records: Map<string, StoredRecord>;
  spaces: Map<string, Space>;
  groups: Map<string, GroupEntry>;
  gone: Map<string, number>;
  groupPosition: number;
};

/** Persist the opaque requests from the real device. Only their public headers are returned. */
class VaultServer {
  publicKey = recipient();
  vault?: Header;
  sharing?: Sharing;
  retired: RetiredKey[] = [];
  records = new Map<string, StoredRecord>();
  removedGroup?: { id: string; position: number };
  sent: string[] = [];
  private seq = 0;
  private history?: string;
  private previousHistory?: string;
  private restoreSeq = 0;
  private ownedRevision = 1;
  private spaces = new Map<string, Space>();
  private groups = new Map<string, GroupEntry>();
  private gone = new Map<string, number>();
  private groupPosition = 0;
  private groupHistory = groupHistory;

  install(input: NewVault | VaultRotation) {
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
      if (input.own?.length) {
        const position = this.advanceGroups();
        for (const { id, ...own } of input.own) this.saveGroup(id, own, position);
      }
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

  private advanceGroups() {
    this.groupPosition = Math.max(this.groupPosition, this.removedGroup?.position ?? 0) + 1;
    return this.groupPosition;
  }

  private saveGroup(id: string, own: SharingOwnSlot, position: number) {
    const group = { id, own, headers: [], past: [], accepted: true, members: [] };
    this.groups.set(id, { group, position });
    this.gone.delete(id);
  }

  private changeGroups({ groups, delete: removed, trust }: SharingChangesRequest) {
    const position = this.advanceGroups();
    for (const { id, own } of groups ?? []) {
      if (!own) throw new Error("Missing private group slot");
      this.saveGroup(id, own, position);
    }
    for (const id of removed ?? []) {
      this.groups.delete(id);
      this.gone.set(id, position);
    }
    if (!trust) return { history: this.groupHistory, position, revision: null };
    const revision = trust.revision + 1;
    if (this.sharing) this.sharing = { ...this.sharing, trust: trust.sealed, revision };
    return { history: this.groupHistory, position, revision };
  }

  groupPage(since: number): SharingPage | undefined {
    if (!this.vault || !this.sharing) return undefined;
    const removed = this.removedGroup;
    const gone = [...this.gone].filter(([, position]) => position > since).map(([id]) => id);
    if (removed && removed.position > since) gone.push(removed.id);
    return {
      history: this.groupHistory,
      kid: this.vault.kid,
      position: Math.max(this.groupPosition, removed?.position ?? 0),
      revision: this.sharing.revision,
      more: false,
      groups: [...this.groups.values()]
        .filter(({ position }) => position > since)
        .sort(
          (left, right) =>
            left.position - right.position || left.group.id.localeCompare(right.group.id)
        )
        .map(({ group }) => group),
      gone,
    };
  }

  group(id: string) {
    return this.groups.get(id)?.group;
  }

  listSpaces(id: string) {
    return [
      {
        id,
        target: null,
        history: this.history ?? id,
        previousHistory: this.previousHistory ?? null,
        restoreSeq: this.restoreSeq,
        seq: this.seq,
      },
      ...[...this.spaces].map(([id, space]) => ({ id, ...space })),
    ];
  }

  backupPosition(id: string) {
    return {
      keyId: this.vault?.kid,
      ownedRevision: this.ownedRevision,
      spaces: this.listSpaces(id)
        .map(({ id, history, seq }) => ({ id, history, seq }))
        .sort((left, right) => left.id.localeCompare(right.id)),
    };
  }

  private fork(accountId: string, restoreSeq: number) {
    this.previousHistory = this.history ?? accountId;
    this.history = randomUUID();
    this.restoreSeq = restoreSeq;
  }

  private placeSpaces(placements: Placement[]) {
    for (const placement of placements) {
      const { id } = placement.target;
      this.spaces.set(id, {
        seq: 0,
        previousHistory: null,
        restoreSeq: 0,
        ...this.spaces.get(id),
        ...placement,
      });
    }
  }

  private saveRecords(changes: RecordChange[]) {
    for (const { spaceId, kind, id, version, content, removed = false, fileId } of changes) {
      const space = this.spaces.get(spaceId);
      const seq = space ? space.seq + 1 : ++this.seq;
      if (space) this.spaces.set(spaceId, { ...space, seq });
      this.records.set(`${spaceId} ${kind} ${id}`, {
        spaceId,
        kind,
        id,
        version,
        content,
        removed,
        fileId,
        seq,
      });
    }
  }

  private endSpaces(ids: Set<string>) {
    for (const id of ids) this.spaces.delete(id);
    for (const [key, record] of this.records) {
      if (ids.has(record.spaceId)) this.records.delete(key);
    }
  }

  write(accountId: string, { archive, sharing, changes }: Save) {
    const batch = sharing?.groups ? privateGroupEdits.parse(sharing.groups) : undefined;
    const placements = sharing?.spaces ?? [];
    const ended = sharing?.ended ?? [];
    const replacing = archive === "replace";
    const placed = new Set(placements.map(({ target }) => target.id));
    const touched = new Set([
      ...(batch?.groups ?? []).map(({ id }) => id),
      ...placed,
      ...changes.map(({ spaceId }) => spaceId),
    ]);
    const available = new Set([accountId, ...placed, ...(replacing ? [] : this.spaces.keys())]);
    const missing = changes.find(({ spaceId }) => !available.has(spaceId));
    if (missing) throw new Error(`Missing space ${missing.spaceId}`);

    const groups = batch ? this.changeGroups(batch) : undefined;
    if (replacing) {
      this.fork(accountId, 0);
      this.endSpaces(new Set(this.spaces.keys()));
    }
    if (replacing || placements.length || ended.length) this.ownedRevision++;
    this.placeSpaces(placements);
    this.saveRecords(changes);
    if (ended.length) this.endSpaces(new Set(ended.map(({ id }) => id)));
    const spaces =
      replacing && !placements.length
        ? []
        : this.listSpaces(accountId)
            .filter(({ id }) => touched.has(id))
            .map(({ id, history, seq }) => ({ id, history, seq }));
    return { spaces, groups };
  }

  readRecords(input: unknown) {
    const { spaces } = readRecordsSchema.parse(input);
    const positions = new Map(spaces.map(({ id, after }, index) => [id, { after, index }]));
    const rows = [...this.records.values()]
      .flatMap(({ spaceId, ...row }) => {
        const position = positions.get(spaceId);
        return position && row.seq > position.after
          ? [{ spaceId, row, index: position.index }]
          : [];
      })
      .sort((left, right) => left.index - right.index || left.row.seq - right.row.seq)
      .slice(0, 1000);
    let used = 0;
    const pages = new Map<string, SealedRecordDto[]>();
    for (const { spaceId, row } of rows) {
      used += Buffer.byteLength(row.content.kid) + Buffer.byteLength(row.content.sealed);
      if (used > 4 * 1024 * 1024) break;
      const records = pages.get(spaceId) ?? [];
      records.push(row);
      pages.set(spaceId, records);
    }
    const items = [...pages].map(([spaceId, records]) =>
      spaceRecordsSchema.parse({ spaceId, records })
    );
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

  checkpoint(): Checkpoint {
    return {
      seq: this.seq,
      records: new Map(this.records),
      spaces: new Map(this.spaces),
      groups: new Map(this.groups),
      gone: new Map(this.gone),
      groupPosition: this.groupPosition,
    };
  }

  restore(checkpoint?: Checkpoint) {
    this.seq = checkpoint?.seq ?? 0;
    this.fork(account, this.seq);
    this.records = new Map(checkpoint?.records);
    this.groupHistory = randomUUID();
    this.groups = new Map(checkpoint?.groups);
    this.gone = new Map(checkpoint?.gone);
    this.groupPosition = checkpoint?.groupPosition ?? 0;
    const spaces = new Map(checkpoint?.spaces);
    for (const [id, space] of spaces) {
      const current = this.spaces.get(id);
      if (current && current.seq !== space.seq) {
        spaces.set(id, {
          ...space,
          history: randomUUID(),
          previousHistory: current.history,
          restoreSeq: space.seq,
        });
      }
    }
    this.spaces = spaces;
    this.ownedRevision++;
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
      const since = Number(new URL(route.request().url()).searchParams.get("since"));
      const data = server.groupPage(since);
      return data
        ? route.fulfill({ json: { data } })
        : route.fulfill({ status: 404, json: { error: "Not found", code: "VAULT_MISSING" } });
    }
  );
  await page.route(/\/web\/api\/auth\/sharing\/groups\/[^/?]+(?:\?.*)?$/, (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    const id = new URL(route.request().url()).pathname.split("/").at(-1);
    const data = id && server.group(id);
    return data
      ? route.fulfill({ json: { data } })
      : route.fulfill({ status: 404, json: { error: "Not found", code: "ENTITY_NOT_FOUND" } });
  });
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
    switch (path) {
      case "spaces": {
        const spaces = server
          .listSpaces(id)
          .map((space) => ({ ...space, owner, role: "owner", members: [] }));
        return route.fulfill({ json: { data: { spaces } } });
      }
      case "invitations":
        return route.fulfill({ json: { items: [], total: 0 } });
      case "records":
        return route.fulfill({ json: server.readRecords(request.postDataJSON()) });
      case "backup-position":
        return route.fulfill({ json: { data: server.backupPosition(id) } });
      case "backup-collisions":
        return route.fulfill({ json: { data: [] } });
      case "changes":
      case "restore":
        return route.fulfill({
          json: { data: server.write(id, request.postDataJSON()) },
        });
    }
    return route.abort();
  });
  return server;
}
