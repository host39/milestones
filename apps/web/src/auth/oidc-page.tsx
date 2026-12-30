import { AuthError } from "@web/auth/api";
import { finishOidc, startOidc } from "@web/auth/oidc";
import { providerAccountLabel } from "@web/auth/provider-account";
import { ProviderAccountPicker } from "@web/auth/provider-account-picker";
import { PageTitle } from "@web/components/Layout/PageTitle";
import { type SubmitEvent, useEffect, useRef, useState } from "react";

export default function OidcPage({ callback }: { callback: boolean }) {
  const attempt = useRef<Promise<void> | null>(null);
  const [error, setError] = useState("");
  const [connecting, setConnecting] = useState(callback);
  useEffect(() => {
    if (!callback) return;
    let active = true;
    attempt.current ??= finishOidc();
    void attempt.current.catch((failure: unknown) => {
      if (active)
        setError(
          failure instanceof AuthError && failure.status === 409
            ? failure.message
            : "Could not complete provider sign-in. Return to Milestones to try again."
        );
    });
    return () => {
      active = false;
    };
  }, [callback]);

  function connect(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault();
    if (connecting) return;
    const label = providerAccountLabel(event.currentTarget);
    setConnecting(true);
    void startOidc(label).catch(() =>
      setError("Could not complete provider sign-in. Return to Milestones to try again.")
    );
  }

  return (
    <main className="auth">
      <PageTitle page="Sign In" />
      <div className="auth-panel">
        <h1>Sign In</h1>
        {error ? (
          <>
            <p role="alert">{error}</p>
            <a href="/">Back to Milestones</a>
          </>
        ) : connecting ? (
          <p role="status">Connecting to your sign-in provider…</p>
        ) : (
          <form method="post" className="dialog-form" onSubmit={connect}>
            <ProviderAccountPicker method="oidc" />
            <button type="submit" className="primary">
              Continue to Provider
            </button>
          </form>
        )}
      </div>
    </main>
  );
}
