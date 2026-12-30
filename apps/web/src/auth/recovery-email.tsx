import {
  authRoutes,
  codeForServer,
  emailChangeBodySchema,
  emailChangeRequestSchema,
  emailConfirmRequestSchema,
  userBodySchema,
} from "@rsauth/contracts";
import { AuthError, ownerPost } from "@web/auth/api";
import { rememberEmailDevice } from "@web/auth/email-device";
import { confirmPassword } from "@web/auth/password";
import { Modal } from "@web/workspace/controls";
import { type FormEvent, useState } from "react";

type Stage =
  { kind: "address" } | { kind: "password"; email: string } | { kind: "code"; email: string };

function explainEmailError(error: unknown) {
  if (!(error instanceof AuthError))
    return "Couldn’t verify the address. Check your connection and try again.";
  switch (error.code) {
    case "INVALID_CODE":
      return "That code didn’t work. Use the latest code or request a new email.";
    case "EMAIL_TAKEN":
      return "This address has already been verified by another account.";
    case "INVALID_CREDENTIALS":
      return "Check your password and try again.";
    case "STEP_UP_REQUIRED":
    case "MFA_ENROLLMENT_REQUIRED":
      return "Sign out, sign in with your password and second factor, then try again.";
    case "REAUTH_REQUIRED":
      return "Sign in again before verifying a new email address.";
    default:
      return error.message;
  }
}

export function RecoveryEmail({
  account,
  verified,
  close,
}: {
  account: { id: string; username: string; email?: string };
  verified: (email: string) => void;
  close: () => void;
}) {
  const [stage, setStage] = useState<Stage>({ kind: "address" });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [confirmed, setConfirmed] = useState<string>();

  async function send(email: string) {
    try {
      const body = emailChangeRequestSchema.parse({ email });
      const response = await ownerPost(account.id, authRoutes.emailChange, body);
      emailChangeBodySchema.parse(await response.json());
      setStage({ kind: "code", email });
    } catch (failure) {
      if (
        failure instanceof AuthError &&
        failure.code === "REAUTH_REQUIRED" &&
        stage.kind === "address"
      ) {
        setStage({ kind: "password", email });
        return;
      }
      throw failure;
    }
  }

  async function confirm(typed: string) {
    const code = await codeForServer(location.origin, typed);
    if (!code) {
      setError("That code didn’t work. Use the latest code or request a new email.");
      return;
    }
    const body = emailConfirmRequestSchema.parse({ code });
    const response = await ownerPost(account.id, authRoutes.emailConfirm, body);
    const { data } = userBodySchema.parse(await response.json());
    if (data.id !== account.id || !data.email) throw new Error();
    setConfirmed(data.email);
    verified(data.email);
    void rememberEmailDevice(account.id, data.email);
  }

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy) return;
    const form = event.currentTarget;
    const input = new FormData(form);
    form.reset();
    setBusy(true);
    setError("");
    try {
      if (stage.kind === "address") await send(String(input.get("email") ?? ""));
      if (stage.kind === "password") {
        await confirmPassword(account.id, account.username, String(input.get("password") ?? ""));
        await send(stage.email);
      }
      if (stage.kind === "code") await confirm(String(input.get("code") ?? ""));
    } catch (failure) {
      setError(explainEmailError(failure));
    } finally {
      setBusy(false);
    }
  }

  function dismiss() {
    if (!busy) close();
  }

  return (
    <Modal title="Recovery Email" variant="small-dialog" close={dismiss}>
      {confirmed ? (
        <div className="dialog-form">
          <p role="status">{confirmed} is verified and can be used to recover your account.</p>
          <p>Your other sessions and access tokens have ended.</p>
          <button type="button" className="control" onClick={close}>
            Back to Settings
          </button>
        </div>
      ) : (
        <form className="dialog-form" onSubmit={(event) => void submit(event)} key={stage.kind}>
          {stage.kind === "address" && (
            <>
              <p>Verify an email address to use it if you forget your password.</p>
              <label>
                Email Address
                <input
                  name="email"
                  type="email"
                  autoComplete="email"
                  defaultValue={account.email}
                  required
                  disabled={busy}
                />
              </label>
            </>
          )}
          {stage.kind === "password" && (
            <>
              <p>Confirm your password to send a verification code to {stage.email}.</p>
              <p>If you sign in through an identity provider, sign in again before trying.</p>
              <label>
                Current Password
                <input
                  name="password"
                  type="password"
                  autoComplete="current-password"
                  required
                  disabled={busy}
                />
              </label>
            </>
          )}
          {stage.kind === "code" && (
            <>
              <p>Enter the verification code sent to {stage.email}.</p>
              <label>
                Email Verification Code
                <input
                  name="code"
                  autoComplete="one-time-code"
                  maxLength={24}
                  required
                  disabled={busy}
                />
              </label>
            </>
          )}
          {error && <p role="alert">{error}</p>}
          <div className="form-actions">
            {stage.kind !== "address" ? (
              <button
                type="button"
                className="control"
                disabled={busy}
                onClick={() => {
                  setStage({ kind: "address" });
                  setError("");
                }}
              >
                Use Another Address
              </button>
            ) : (
              <button type="button" className="control" disabled={busy} onClick={close}>
                Back to Settings
              </button>
            )}
            <button type="submit" className="primary" disabled={busy}>
              {stage.kind === "code" ? "Verify Email" : "Send Verification Code"}
            </button>
          </div>
        </form>
      )}
    </Modal>
  );
}
