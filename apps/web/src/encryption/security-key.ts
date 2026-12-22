import type { Credential } from "@milestones/wasm";
import { type Account, call, EncryptionError, type Vault, type Way } from "@web/encryption/client";

const rpId = () => window.location.hostname;

export function hasSecurityKeys() {
  return "PublicKeyCredential" in window && "parseRequestOptionsFromJSON" in PublicKeyCredential;
}

function base64url(bytes: BufferSource) {
  const view = ArrayBuffer.isView(bytes)
    ? new Uint8Array(bytes.buffer, bytes.byteOffset, bytes.byteLength)
    : new Uint8Array(bytes);
  return btoa(String.fromCharCode(...view))
    .replaceAll("+", "-")
    .replaceAll("/", "_")
    .replaceAll("=", "");
}

function read(credential: globalThis.Credential | null): Credential {
  if (!(credential instanceof PublicKeyCredential))
    throw new EncryptionError("SECURITY_KEY_UNSUPPORTED", "");
  const { prf, credProps } = credential.getClientExtensionResults();
  const first = prf?.results?.first;
  return {
    id: credential.id,
    rawId: base64url(credential.rawId),
    type: credential.type,
    clientExtensionResults: {
      prf: prf && { enabled: prf.enabled, results: first && { first: base64url(first) } },
      credProps,
    },
  };
}

async function askKey(options: PublicKeyCredentialRequestOptionsJSON) {
  const publicKey = PublicKeyCredential.parseRequestOptionsFromJSON(options);
  return read(await navigator.credentials.get({ publicKey }));
}

export async function askSecurityKey(vault: Vault) {
  return askKey(await call("unlockOptions", vault, rpId()));
}

/** Makes a key and uses it again, because some give another secret after their creation. */
export async function createSecurityKey(
  account: Account,
  vault: Vault,
  label: string
): Promise<Way> {
  const { options, salt } = await call("createOptions", vault, rpId(), account);
  const publicKey = PublicKeyCredential.parseCreationOptionsFromJSON(options);
  const created = read(await navigator.credentials.create({ publicKey }));
  const again = await call("confirmOptions", rpId(), created.rawId, salt);
  const confirmed = [await askKey(again)];
  if (!created.clientExtensionResults.prf?.results?.first) confirmed.push(await askKey(again));
  return { kind: "security_key", label, rpId: rpId(), salt, created, confirmed };
}
