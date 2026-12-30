import { AuthError, claimForwardSetup, explain, forwardSignIn } from "@web/auth/api";
import { messages } from "@web/auth/messages";
import { providerAccountLabel } from "@web/auth/provider-account";
import { ProviderAccountPicker } from "@web/auth/provider-account-picker";
import { type SubmitEvent, useState } from "react";

type Props = {
  needsSetup: boolean;
  onSignedIn: () => void;
};

export function ForwardSignIn({ needsSetup, onSignedIn }: Props) {
  const [account, setAccount] = useState<{ id: string; displayName: string }>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  async function connect(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy) return;
    const label = providerAccountLabel(event.currentTarget);
    setBusy(true);
    setError("");
    try {
      const account = await forwardSignIn(label);
      if (needsSetup) setAccount(account);
      else onSignedIn();
    } catch (caught) {
      setError(
        caught instanceof AuthError && caught.status === 401
          ? "Sign in through your reverse proxy and try again."
          : explain(caught)
      );
    } finally {
      setBusy(false);
    }
  }

  async function setup(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy || !account) return;
    const form = event.currentTarget;
    const setupToken = String(new FormData(form).get("forwardSetupToken") ?? "").trim();
    form.reset();
    setBusy(true);
    setError("");
    try {
      await claimForwardSetup(account.id, setupToken);
      onSignedIn();
    } catch (caught) {
      setError(explain(caught));
    } finally {
      setBusy(false);
    }
  }

  return (
    <section aria-label="Reverse proxy sign-in">
      {account ? (
        <form method="post" className="dialog-form" onSubmit={setup}>
          <fieldset disabled={busy}>
            <p>
              {messages.signedIn} <strong>{account.displayName}</strong>
            </p>
            <label>
              {messages.setup}
              <input name="forwardSetupToken" type="password" autoComplete="off" required />
            </label>
            <button type="submit" className="primary">
              {messages.first}
            </button>
          </fieldset>
        </form>
      ) : (
        <form method="post" className="dialog-form" onSubmit={connect}>
          <fieldset disabled={busy}>
            <ProviderAccountPicker method="forward" />
            <button type="submit" className="control">
              Sign In with Reverse Proxy
            </button>
          </fieldset>
        </form>
      )}
      {error && <p role="alert">{error}</p>}
    </section>
  );
}
