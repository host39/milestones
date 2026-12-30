import { type AccessTokenChoice, accessTokenChoiceSchema } from "@rsauth/contracts";
import { AuthError, explain, verify } from "@web/auth/api";
import { messages } from "@web/auth/messages";
import type { Challenge } from "@web/auth/password";
import { PageTitle } from "@web/components/Layout/PageTitle";
import { type SubmitEvent, useEffect, useState } from "react";

type Props = {
  challenge: Challenge;
  administratorMfaReset: boolean;
  accessTokenChoice: boolean;
  onSignedIn: () => void;
  cancel: (reason: string) => void;
};

export function Verification({
  challenge,
  administratorMfaReset,
  accessTokenChoice,
  onSignedIn,
  cancel,
}: Props) {
  const { step, secret } = challenge;
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  useEffect(() => {
    if (busy) return;
    const timer = window.setTimeout(
      () => cancel(messages.expired),
      Date.parse(step.expiresAt) - Date.now()
    );
    return () => window.clearTimeout(timer);
  }, [busy, cancel, step.expiresAt]);

  async function submit(code?: string, accessTokens?: AccessTokenChoice) {
    setBusy(true);
    setError("");
    try {
      await verify(step, code, accessTokens);
      challenge.rotate?.();
      onSignedIn();
    } catch (caught) {
      setError(
        code === undefined && !(caught instanceof AuthError) ? messages.keyFailed : explain(caught)
      );
      setBusy(false);
    }
  }

  const chooseTokens = step.status === "mfa_enrollment_required" && accessTokenChoice;

  function submitCode(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault();
    const fields = new FormData(event.currentTarget);
    const choice = accessTokenChoiceSchema.safeParse(fields.get("accessTokens"));
    if (chooseTokens && !choice.success) return;
    event.currentTarget.reset();
    void submit(String(fields.get("code")), choice.data);
  }

  const title = secret ? messages.enroll : messages.verify;
  const totp = Boolean(secret) || step.factors.includes("totp");
  const recovery = step.factors.includes("recovery_code");
  const key =
    step.factors.includes("webauthn") &&
    typeof globalThis.PublicKeyCredential?.parseRequestOptionsFromJSON === "function";
  const label = recovery ? (totp ? messages.codeOrRecovery : messages.recovery) : messages.code;

  return (
    <>
      <PageTitle page={title} />
      <h1>{title}</h1>
      {secret && (
        <>
          <p>{messages.enrollment}</p>
          {!chooseTokens && (
            <p>Enrolling an authenticator ends any existing personal access tokens.</p>
          )}
          <code>{secret}</code>
        </>
      )}
      <form method="post" onSubmit={submitCode}>
        <fieldset disabled={busy}>
          {(totp || recovery) && (
            <>
              <label>
                {label}
                <input
                  name="code"
                  inputMode={recovery ? "text" : "numeric"}
                  autoComplete="one-time-code"
                  maxLength={32}
                  required
                />
              </label>
              <TokenChoice offered={chooseTokens} />
              <button type="submit" className="primary">
                {messages.submit}
              </button>
            </>
          )}
          {key && (
            <button type="button" className="control" onClick={() => submit()}>
              {messages.key}
            </button>
          )}
          {!key && !totp && !recovery && <p>{messages.unsupportedFactor}</p>}
          {error && <p role="alert">{error}</p>}
          <button type="button" className="text-button" onClick={() => cancel("")}>
            {messages.cancel}
          </button>
        </fieldset>
      </form>
      {administratorMfaReset && !secret && <p>{messages.administratorMfaReset}</p>}
    </>
  );
}

function TokenChoice({ offered }: { offered: boolean }) {
  if (!offered) return null;
  return (
    <label>
      Personal Access Tokens
      <select name="accessTokens" defaultValue="" required>
        <option value="" disabled>
          Choose what happens to existing tokens
        </option>
        <option value="end">End Existing Tokens</option>
        <option value="keep">Keep Existing Tokens</option>
      </select>
    </label>
  );
}
