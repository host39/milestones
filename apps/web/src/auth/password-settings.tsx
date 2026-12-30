import { newPasswordSchema } from "@rsauth/contracts";
import { ApiError } from "@web/api/errors";
import { AuthError } from "@web/auth/api";
import { browserPassword, changePassword, type PasswordTransport } from "@web/auth/password";
import { Modal } from "@web/workspace/controls";
import { type FormEvent, useState } from "react";

function explain(error: unknown) {
  if (error instanceof AuthError && error.status === 401)
    return "The current password is incorrect.";
  if (error instanceof ApiError) {
    if (error.code === "PASSWORD_CHANGE_UNAVAILABLE") {
      return "Password changes are unavailable with this server’s database configuration.";
    }
    if (error.code === "STEP_UP_REQUIRED") {
      return "Sign out and sign in again with your second factor, then change your password.";
    }
    if (error.code === "MFA_ENROLLMENT_REQUIRED") {
      return "Sign in again and set up your second factor before changing your password.";
    }
    if (error.status === 404) return "Password changes are unavailable on this server.";
    if (error.status === 401) return "Sign in again to change your password.";
    if (error.status < 500) return error.message;
  }
  return "Couldn’t confirm the password change. Check your connection before trying again.";
}

export function PasswordSettings({
  owner,
  username,
  transport,
  explainFailure,
  close,
}: {
  owner: string;
  username: string;
  transport?: PasswordTransport;
  explainFailure?: (error: unknown) => string | undefined;
  close: () => void;
}) {
  const [busy, setBusy] = useState(false);
  const [changed, setChanged] = useState(false);
  const [error, setError] = useState("");

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy) return;
    const form = event.currentTarget;
    const values = new FormData(form);
    const current = String(values.get("current") ?? "");
    const password = String(values.get("password") ?? "");
    if (password !== values.get("confirm")) {
      setError("The new passwords don’t match.");
      return;
    }
    setError("");
    setBusy(true);
    try {
      const selected = transport ?? browserPassword(owner);
      const minLength = await selected.passwordMinLength();
      const chosen = newPasswordSchema(minLength).safeParse(password);
      if (!chosen.success) {
        setError(chosen.error.issues[0]?.message ?? "Enter a new password.");
        return;
      }
      form.reset();
      await changePassword(owner, username, current, chosen.data, selected);
      setChanged(true);
    } catch (failure) {
      setError(explainFailure?.(failure) ?? explain(failure));
    } finally {
      setBusy(false);
    }
  }

  function dismiss() {
    if (!busy) close();
  }

  return (
    <Modal title="Change Password" variant="small-dialog" close={dismiss}>
      {changed ? (
        <div className="dialog-form">
          <p role="status">Password changed. Your other sessions and access tokens have ended.</p>
          <button type="button" className="control" onClick={close}>
            Back to Settings
          </button>
        </div>
      ) : (
        <form className="dialog-form" onSubmit={(event) => void submit(event)}>
          <p>
            Changing your password signs out your other sessions and revokes your access tokens.
          </p>
          <input
            type="text"
            name="username"
            autoComplete="username"
            value={username}
            readOnly
            hidden
          />
          <label>
            Current Password
            <input
              name="current"
              type="password"
              autoComplete="current-password"
              required
              disabled={busy}
            />
          </label>
          <label>
            New Password
            <input
              name="password"
              type="password"
              autoComplete="new-password"
              required
              disabled={busy}
            />
          </label>
          <label>
            Confirm New Password
            <input
              name="confirm"
              type="password"
              autoComplete="new-password"
              required
              disabled={busy}
            />
          </label>
          {error && <p role="alert">{error}</p>}
          <div className="form-actions">
            <button type="button" className="control" onClick={close} disabled={busy}>
              Back to Settings
            </button>
            <button type="submit" className="primary" disabled={busy}>
              {busy ? "Changing Password…" : "Change Password"}
            </button>
          </div>
        </form>
      )}
    </Modal>
  );
}
