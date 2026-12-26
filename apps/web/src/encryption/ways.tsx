import type { Secret } from "@milestones/wasm";
import { AuthError } from "@web/auth/api";
import { readExportKey } from "@web/auth/password";
import { type Account, EncryptionError, type Slot, type Way } from "@web/encryption/client";

export const wayNames: Record<Slot["kind"], string> = {
  password: "Sign-in Password",
  passphrase: "Passphrase",
  recovery_key: "Recovery Key",
  security_key: "Security Key",
  server: "The Server",
};

/** The typed ways. A security key has its own dialog in the browser. */
export type TypedKind = Exclude<Slot["kind"], "security_key" | "server">;

export async function typedSecret(
  account: Account,
  kind: TypedKind,
  text: string
): Promise<Secret> {
  switch (kind) {
    case "password":
      return { kind, exportKey: await readExportKey(account.username, text) };
    case "passphrase":
      return { kind, passphrase: text };
    case "recovery_key":
      return { kind, key: text };
  }
}

export async function typedWay(
  account: Account,
  kind: "password" | "passphrase",
  text: string
): Promise<Way> {
  return kind === "password"
    ? { kind, label: "", exportKey: await readExportKey(account.username, text) }
    : { kind, label: "", passphrase: text };
}

const explanations: Record<string, string> = {
  WRONG_SECRET: "That didn’t unlock your data. Check it and try again.",
  STALE_PASSWORD:
    "Your password changed since you set it up here. Unlock another way, then add the new password in Settings.",
  RECOVERY_KEY_TYPO: "The recovery key has a typo. Check it and try again.",
  WEAK_PASSPHRASE: "Use a longer passphrase, at least 12 characters.",
  SECURITY_KEY_UNSUPPORTED:
    "This browser or security key can’t unlock encrypted data. Use another way.",
  ENCRYPTION_ROLLBACK:
    "The server sent an older key than this browser has seen, so nothing was unlocked. Ask the administrator whether a backup was restored.",
  ENCRYPTION_FAILED: "The server sent something that your key can’t open. Nothing was changed.",
  ENCRYPTION_STARTED_OVER:
    "This account started over on the server. Review your recovery options before opening it again.",
  ONLY_MY_DEVICES:
    "This browser remembers that only your devices could open your data. It refused the server’s key.",
  ENCRYPTION_UNPROVEN: "The vault could not be verified. Your data is still locked.",
  ENCRYPTION_LOCKED: "Your data was locked. Unlock it and try again.",
  REAUTH_REQUIRED: "Sign out, sign in again and repeat this within a few minutes.",
  OFFLINE: "Can’t reach the server. Check your connection and try again.",
};

export function explanationOf(code = "") {
  if (Object.hasOwn(explanations, code)) return explanations[code];
}

export function explain(error: unknown) {
  if (error instanceof AuthError) return error.message;
  if (error instanceof DOMException) return "The security key wasn’t used. Try again.";
  if (error instanceof EncryptionError) {
    const { code, message } = error;
    const known = explanationOf(code);
    if (known) return known;
    if (message && code !== "INTERNAL_ERROR") return message;
  }
  return "That didn’t work. Check your connection and try again.";
}

export function WayField({
  kind,
  isNew,
  autoFocus,
}: {
  kind: TypedKind;
  isNew?: boolean;
  autoFocus?: boolean;
}) {
  const isRecovery = kind === "recovery_key";
  return (
    <label>
      {isNew && kind === "passphrase" ? "New Passphrase" : wayNames[kind]}
      <input
        key={kind}
        name="secret"
        type={isRecovery ? "text" : "password"}
        autoComplete={kind === "password" ? "current-password" : "off"}
        autoCapitalize="none"
        spellCheck={false}
        minLength={isNew && kind === "passphrase" ? 12 : undefined}
        // biome-ignore lint/a11y/noAutofocus: the only field of the screen
        autoFocus={autoFocus}
        required
      />
    </label>
  );
}
