/**
 * The engine of an encrypted account (`packages/client`), compiled to WebAssembly.
 *
 * It runs in a worker without network access: `Host` is how it reaches the server and the sealed
 * records that the device keeps. Errors have a code as their `name`.
 */
import init, {
  checkBackupSize,
  confirmOptions as confirmWithOptions,
  createOptions as createWithOptions,
  Device as Engine,
  memoryPlace,
  newRecoveryKey,
  unlockOptions as unlockWithOptions,
} from "#pkg/milestones_wasm.js";

export { checkBackupSize, memoryPlace, newRecoveryKey };

export type Account = { id: string; name: string; username: string };
export type RetainedGoalAttachment = {
  id: string;
  fileName: string;
  revision: string;
  history: string;
};
type Download = [string, string, Uint8Array<ArrayBuffer>];

/** `[status, headers, body]`. */
export type Answer = [number, string, Uint8Array<ArrayBuffer>];
export type Input = string | Uint8Array | undefined;

export type Host = {
  /** Nothing when the server did not answer. */
  send(method: string, path: string, body: Input): Promise<Answer | undefined>;
  bindCache(identity: string): void;
  remember(seen: string): Promise<boolean>;
  kept(space: string): Promise<string>;
  keep(space: string, after: string, records: string): Promise<boolean>;
  dropKept(space: string): Promise<void>;
  forgetReviewed(space: string, records: string): Promise<boolean>;
};

export type SlotKind = "passphrase" | "recovery_key" | "password" | "security_key" | "server";

/** A way to unlock, as the server stores it. */
export type Slot = {
  id: string;
  kind: SlotKind;
  label: string;
  rpId?: string;
  /** The sign-in password changed since. */
  stale?: boolean;
};
export type Vault = { kid: string; epoch: number; slots: Slot[] };

/** `credential.toJSON()` with the PRF result in base64url. */
export type Credential = {
  id: string;
  rawId: string;
  type: string;
  clientExtensionResults: {
    prf?: { enabled?: boolean; results?: { first: string } };
    credProps?: { rk?: boolean };
  };
};

export type Way =
  | { kind: "passphrase"; label: string; passphrase: string }
  | { kind: "recovery_key"; label: string; key: string }
  | { kind: "password"; label: string; exportKey: string }
  | {
      kind: "security_key";
      label: string;
      rpId: string;
      salt: string;
      created: Credential;
      confirmed: Credential[];
    };

export type Secret =
  | { kind: "passphrase"; passphrase: string }
  | { kind: "recovery_key"; key: string }
  | { kind: "password"; exportKey: string }
  | { kind: "security_key"; credential: Credential }
  | { kind: "kept"; keys: string };

/** Someone's key, for the two people to compare. */
export type KeyCheck = {
  account: string;
  code: string;
  own: string;
  standing: "new" | "changed" | "accepted" | "verified";
  contact?: { name: string; saved: string | null };
};

export type Problem = {
  code:
    | "UNREADABLE"
    | "CLOSED"
    | "SHARE_UNAVAILABLE"
    | "CONTACT_UNAVAILABLE"
    | "KEY_NEW"
    | "KEY_CHANGED"
    | "KEY_MISSING"
    | "MEMBER_NEW"
    | "MEMBER_LEFT"
    | "UNFINISHED"
    | "TASKS_ORPHANED"
    | "ASSIGNMENTS_PENDING"
    | "FILE_MISSING"
    | "WENT_BACK";
  target: { kind: "goal" | "project"; id: string } | null;
  account: string | null;
  name: string | null;
  title: string | null;
  count: number;
};

/** What goes into a backup. Without `projectIds` it is the whole account. */
export type BackupChoice = { projectIds?: string[]; includeAttachments: boolean };

/** What is in a backup. Only one of a whole account has a token, which allows replacing all. */
export type BackupPreview = {
  version: number;
  createdAt: string;
  projects: number;
  goals: number;
  tasks: number;
  subtasks: number;
  attachments: number;
  omissions?: string[];
  replacementToken?: string;
};

export function load(module: ArrayBuffer) {
  return init({ module_or_path: module });
}

export function unlockOptions(vault: Vault, rpId: string): PublicKeyCredentialRequestOptionsJSON {
  return JSON.parse(unlockWithOptions(JSON.stringify(vault), rpId));
}

export function createOptions(
  vault: Vault,
  rpId: string,
  account: Account
): { options: PublicKeyCredentialCreationOptionsJSON; salt: string } {
  return JSON.parse(createWithOptions(JSON.stringify(vault), rpId, JSON.stringify(account)));
}

export function confirmOptions(
  rpId: string,
  credential: string,
  salt: string
): PublicKeyCredentialRequestOptionsJSON {
  return JSON.parse(confirmWithOptions(rpId, credential, salt));
}

/** An unlocked account. */
export class Device {
  readonly #engine: Engine;

  private constructor(engine: Engine) {
    this.#engine = engine;
  }

  static async open(
    host: Host,
    account: Account,
    vault: Vault | undefined,
    secret: Secret | undefined,
    seen: string | undefined,
    reviewRestore: boolean
  ) {
    return new Device(
      await Engine.open(
        host,
        JSON.stringify(account),
        vault && JSON.stringify(vault),
        secret && JSON.stringify(secret),
        seen,
        reviewRestore
      )
    );
  }

  static startOver(host: Host, kid: string) {
    return Engine.startOver(host, kid);
  }

  keys() {
    return this.#engine.keys();
  }

  /** What the device keeps for the next `open`. */
  seen() {
    return this.#engine.seen();
  }

  sync() {
    return this.#engine.sync();
  }

  request(method: string, path: string, headers: [string, string][], body: Input) {
    const answer = this.#engine.request(method, path, JSON.stringify(headers), body);
    return answer as Promise<unknown> as Promise<Answer>;
  }

  /** The request for the assistant as `[path, body]`, or the answer that refuses it. */
  chat(path: string, body: string) {
    return this.#engine.chat(path, body) as Promise<unknown> as Promise<[string, string] | Answer>;
  }

  upload(path: string, name: string, type: string, bytes: Uint8Array) {
    return this.#engine.upload(path, name, type, bytes) as Promise<unknown> as Promise<Answer>;
  }

  /** `[name, type, bytes]`. */
  download(path: string) {
    const file = this.#engine.download(path);
    return file as Promise<unknown> as Promise<Download>;
  }

  async retainedGoalAttachments(): Promise<RetainedGoalAttachment[]> {
    return JSON.parse(await this.#engine.retainedGoalAttachments());
  }

  downloadRetainedGoalAttachment(id: string) {
    return this.#engine.downloadRetainedGoalAttachment(id) as Promise<unknown> as Promise<Download>;
  }

  removeRetainedGoalAttachment(file: RetainedGoalAttachment) {
    return this.#engine.removeRetainedGoalAttachment(file.id, file.revision, file.history);
  }

  async backUp(choice: BackupChoice, password?: string) {
    const [bytes, reported] = (await this.#engine.backUp(
      JSON.stringify(choice),
      password
    )) as unknown as [Uint8Array<ArrayBuffer>, string];
    return { bytes, omissions: JSON.parse(reported) as string[] | null };
  }

  async previewBackup(file: Uint8Array, password?: string): Promise<BackupPreview> {
    return JSON.parse(await this.#engine.previewBackup(file, password));
  }

  /** Adds a backup, or uses its preview token to replace data or reassign colliding IDs. */
  async restoreBackup(
    file: Uint8Array,
    password: string | undefined,
    replacement: string | undefined,
    transfer?: string
  ): Promise<BackupPreview> {
    return JSON.parse(await this.#engine.restoreBackup(file, password, replacement, transfer));
  }

  async problems(): Promise<Problem[]> {
    return JSON.parse(await this.#engine.problems());
  }

  previousBackup() {
    return this.#engine.previousBackup() as Promise<unknown> as Promise<
      [Uint8Array<ArrayBuffer>, string]
    >;
  }

  acceptServerCopy(receipt: string) {
    return this.#engine.acceptServerCopy(receipt);
  }

  async keyOf(account: string): Promise<KeyCheck | null> {
    return JSON.parse(await this.#engine.keyOf(account));
  }

  acceptKey(account: string, code: string, verified: boolean) {
    return this.#engine.acceptKey(account, code, verified);
  }

  /** Lets someone into the shared goal or project `target`. */
  admit(target: string, account: string, code: string, verified: boolean) {
    return this.#engine.admit(target, account, code, verified);
  }

  async vault(): Promise<Vault> {
    return JSON.parse(await this.#engine.vault());
  }

  async addWay(way: Way, replaced?: string): Promise<Vault> {
    return JSON.parse(await this.#engine.addWay(JSON.stringify(way), replaced));
  }

  async removeWay(slot: string): Promise<Vault> {
    return JSON.parse(await this.#engine.removeWay(slot));
  }

  onlyMyDevices(ways: Way[]) {
    return this.#engine.onlyMyDevices(JSON.stringify(ways));
  }

  openToServer() {
    return this.#engine.openToServer();
  }

  restoreServerKey() {
    return this.#engine.restoreServerKey();
  }

  replaceKey(ways: Way[]) {
    return this.#engine.replaceKey(JSON.stringify(ways));
  }
}
