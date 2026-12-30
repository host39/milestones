import { Wordmark } from "@web/android/account";
import {
  type Account,
  acknowledgeStartOver,
  code,
  message,
  needsSession,
  startOver,
  unlock,
} from "@web/android/api";
import { messages } from "@web/auth/messages";
import { PageTitle } from "@web/components/Layout/PageTitle";
import { ServerBehind } from "@web/encryption/warnings";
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
  const [older, setOlder] = useState(encryption.state === "locked" && encryption.rollback);
  const [reviewed, setReviewed] = useState(false);
  const [startingOver, setStartingOver] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const typed = typedKinds.filter(
    (kind) => encryption.state === "locked" && encryption.ways.includes(kind)
  );
  const [kind, setKind] = useState(typed[0] ?? "recovery_key");

  const locked = encryption.state === "locked";
  const missingServerKey = locked && encryption.keyLost;
  const securityKeyOnly = locked && typed.length === 0 && encryption.ways.includes("security_key");
  const canStartOver = locked && !reviewed;
  const needsReview = older && !reviewed;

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
      if (reason === "ENCRYPTION_ROLLBACK") {
        setReviewed(false);
        setOlder(true);
      } else if (reason === "REAUTH_REQUIRED") {
        setError("Sign out and sign in again before starting over.");
      } else setError(explanationOf(reason) ?? message(failure));
    } finally {
      setBusy(false);
    }
  }

  function submit(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault();
    const fields = new FormData(event.currentTarget);
    const review =
      reviewed && encryption.state === "locked"
        ? { reviewedKey: encryption.kid, reviewedEpoch: encryption.epoch }
        : undefined;
    void run(() => unlock(account, kind, String(fields.get("secret")), fields.has("stay"), review));
  }

  function content() {
    if (encryption.state === "unproven") {
      return (
        <>
          <PageTitle page="Vault Could Not Be Verified" />
          <h1>Vault Could Not Be Verified</h1>
          <p>Keep this device’s saved copy and ask your administrator to check the server.</p>
        </>
      );
    }
    if (encryption.state === "started_over") {
      return (
        <>
          <PageTitle page="Account Started Over" />
          <h1>Account Started Over</h1>
          <p>The server says your earlier data was deleted. Continue only if you started over.</p>
          <button
            type="button"
            className="control"
            disabled={busy}
            onClick={() => void run(() => acknowledgeStartOver(account))}
          >
            I Started Over
          </button>
        </>
      );
    }
    if (needsReview) {
      return <ServerBehind device="phone" busy={busy} confirm={() => setReviewed(true)} />;
    }
    if (startingOver) {
      return (
        <>
          <PageTitle page="Start Over" />
          <h1>Start Over</h1>
          <p>
            This permanently deletes the data in this account. Use another device or another way to
            unlock if you still have one.
          </p>
          <button
            type="button"
            className="control"
            disabled={busy}
            onClick={() => setStartingOver(false)}
          >
            Cancel
          </button>
          <button
            type="button"
            className="primary"
            disabled={busy}
            onClick={() => void run(() => startOver(account))}
          >
            Delete My Data and Start Over
          </button>
        </>
      );
    }
    return (
      <>
        <PageTitle page="Unlock Your Data" />
        <h1>Unlock Your Data</h1>
        {missingServerKey ? (
          <p>
            The server lost its key. Use a device that can still open this account to repair server
            access.
          </p>
        ) : (
          <p>Your data is encrypted. Unlock it with one of your saved methods.</p>
        )}
        {typed.length > 0 && (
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
        )}
        {securityKeyOnly && (
          <p>Use your security key on another device or open Milestones in a web browser.</p>
        )}
        {canStartOver && (
          <button type="button" className="text-button" onClick={() => setStartingOver(true)}>
            I Can No Longer Unlock My Data
          </button>
        )}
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
