import { finishOidc, startOidc } from "@web/auth/oidc";
import { PageTitle } from "@web/components/Layout/PageTitle";
import { useEffect, useRef, useState } from "react";

export default function OidcPage({ callback }: { callback: boolean }) {
  const attempt = useRef<Promise<void> | null>(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    let active = true;
    attempt.current ??= callback ? finishOidc() : startOidc();
    void attempt.current.catch(() => {
      if (active) setFailed(true);
    });
    return () => {
      active = false;
    };
  }, [callback]);

  return (
    <main className="auth">
      <PageTitle page="Sign In" />
      <div className="auth-panel">
        <h1>Sign In</h1>
        {failed ? (
          <>
            <p role="alert">
              Could not complete provider sign-in. Return to Milestones to try again.
            </p>
            <a href="/">Back to Milestones</a>
          </>
        ) : (
          <p role="status">Connecting to your sign-in provider…</p>
        )}
      </div>
    </main>
  );
}
