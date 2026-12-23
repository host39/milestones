import {
  type Account,
  code,
  confirmEncryptionOff,
  confirmRestored,
  message,
  needsSession,
  unlock,
} from "@web/android/api";
import { messages } from "@web/auth/messages";
import { PageTitle } from "@web/components/Layout/PageTitle";
import { Wordmark } from "@web/components/Layout/Wordmark";
import { EncryptionOff, ServerBehind } from "@web/encryption/warnings";
import { explanationOf, type TypedKind, WayField, wayNames } from "@web/encryption/ways";
import { LogOut } from "lucide-react";
import { type SubmitEvent, useState } from "react";

const typedKinds: TypedKind[] = ["password", "passphrase", "recovery_key"];

/** Shown in place of an encrypted account until the phone has its key. */
export function Unlock({
  account,
  opened,
  recheck,
  signOut,
}: {
  account: Account;
  opened: (account: Account) => void;
  recheck: () => void;
  signOut: () => void;
}) {
  const { encryption } = account;
  const [older, setOlder] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const typed = typedKinds.filter(
    (kind) => encryption.state === "locked" && encryption.ways.includes(kind)
  );
  const [kind, setKind] = useState(typed[0] ?? "recovery_key");

  async function run(action: () => Promise<Account>) {
    setBusy(true);
    setError("");
    try {
      const next = await action();
      setOlder(false);
      opened(next);
    } catch (failure) {
      if (needsSession(failure)) return recheck();
      const reason = code(failure);
      if (reason === "ENCRYPTION_ROLLBACK") setOlder(true);
      else setError(explanationOf(reason) ?? message(failure));
    } finally {
      setBusy(false);
    }
  }

  function submit(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault();
    const fields = new FormData(event.currentTarget);
    void run(() => unlock(account, kind, String(fields.get("secret")), fields.has("stay")));
  }

  function content() {
    if (encryption.state === "off")
      return (
        <EncryptionOff
          device="phone"
          busy={busy}
          confirm={() => void run(() => confirmEncryptionOff(account))}
        />
      );
    if (older)
      return (
        <ServerBehind
          device="phone"
          busy={busy}
          confirm={() => void run(() => confirmRestored(account))}
        />
      );
    return (
      <>
        <PageTitle page="Unlock Your Data" />
        <h1>Unlock Your Data</h1>
        <p>Your data is encrypted. The server can’t open it for you.</p>
        <form method="post" onSubmit={submit}>
          <fieldset disabled={busy}>
            <WayField kind={kind} />
            <label className="check-row">
              <input type="checkbox" name="stay" defaultChecked />
              Stay Unlocked on This Phone
            </label>
            <button type="submit" className="primary">
              {busy ? "Unlocking…" : "Unlock"}
            </button>
            {typed
              .filter((other) => other !== kind)
              .map((other) => (
                <button
                  key={other}
                  type="button"
                  className="text-button"
                  onClick={() => {
                    setKind(other);
                    setError("");
                  }}
                >
                  Use Your {wayNames[other]}
                </button>
              ))}
          </fieldset>
        </form>
      </>
    );
  }

  return (
    <main className="auth">
      <div className="auth-panel">
        <Wordmark />
        {content()}
        {error && <p role="alert">{error}</p>}
        <button type="button" className="text-button" onClick={signOut}>
          <LogOut size={16} aria-hidden /> {messages.signOut}
        </button>
      </div>
    </main>
  );
}
