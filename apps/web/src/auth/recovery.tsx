import {
  codeForServer,
  type EnrollmentResponse,
  newPasswordSchema,
  type PasswordSetResponse,
  redeemPasswordRecovery,
  type SetupStatusResponse,
  startPasswordRecovery,
} from "@rsauth/contracts";
import { AuthError, readSetup, recoveryPost } from "@web/auth/api";
import { solveCaptcha } from "@web/auth/captcha";
import { emailDevice } from "@web/auth/email-device";
import { messages } from "@web/auth/messages";
import { enrollRecoveryPassword } from "@web/auth/password";
import {
  clearRecoveryLanding,
  recoveryLanding,
  recoveryLandingRevision,
  subscribeRecoveryLanding,
} from "@web/auth/recovery-paths";
import { PageTitle } from "@web/components/Layout/PageTitle";
import { endSession, verifiedSessionOwner } from "@web/encryption/storage";
import {
  type FormEvent,
  type ReactNode,
  useCallback,
  useEffect,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";

type Code = { kind: "code"; email: string; requests: string[]; expires: number; resend: number };
type Step =
  | { kind: "email" }
  | Code
  | { kind: "link"; token: string }
  | { kind: "password"; token: string; access?: EnrollmentResponse }
  | { kind: "done"; access: PasswordSetResponse };

type Proof = { token: string } | { email: string; code: string; request: string };

const back = <a href="/">Back to Sign In</a>;

function Card({ title, children }: { title: string; children: ReactNode }) {
  const heading = useRef<HTMLHeadingElement>(null);
  useEffect(() => heading.current?.focus(), []);
  return (
    <main className="auth">
      <PageTitle page={title} />
      <div className="auth-panel">
        <h1 ref={heading} tabIndex={-1}>
          {title}
        </h1>
        {children}
      </div>
    </main>
  );
}

function useSetup(enabled: boolean) {
  const [setup, setSetup] = useState<SetupStatusResponse>();
  const [failed, setFailed] = useState(false);
  const pending = useRef<AbortController>(undefined);
  const retry = useCallback(() => {
    if (!enabled) return;
    pending.current?.abort();
    const controller = new AbortController();
    pending.current = controller;
    setFailed(false);
    void readSetup(controller.signal).then(
      (result) => {
        if (!controller.signal.aborted) setSetup(result);
      },
      () => {
        if (!controller.signal.aborted) setFailed(true);
      }
    );
  }, [enabled]);
  useEffect(() => {
    if (!setup) retry();
    return () => pending.current?.abort();
  }, [retry, setup]);
  return { setup, failed, retry };
}

function recoveryFailure(error: unknown) {
  if (error instanceof AuthError) {
    if (error.code === "INVALID_CAPTCHA") return "Couldn’t complete the email check. Try again.";
    if (error.code === "INVALID_CODE")
      return "That code or link didn’t work. Request a new email and try again.";
    if (error.code === "VALIDATION_ERROR")
      return "Check your details. If your enrollment has expired, request a new email or enrollment link.";
    if (error.status === 403) return "The server refused this recovery request.";
    if (error.status === 429) return error.message;
  }
  return "Couldn’t confirm the request. Check your connection. If you already set a new password, try signing in.";
}

function useRecoveryAction() {
  const request = useRef<AbortController>(undefined);
  const [busy, setBusy] = useState(false);
  const [retryAt, setRetryAt] = useState(0);
  const [status, setStatus] = useState<number>();
  const [error, setError] = useState("");
  useEffect(() => {
    const abort = () => request.current?.abort();
    const unsubscribe = subscribeRecoveryLanding(abort);
    return () => {
      unsubscribe();
      abort();
    };
  }, []);
  useEffect(() => {
    if (!retryAt) return;
    const timeout = window.setTimeout(
      () => setRetryAt(0),
      Math.min(2147483647, Math.max(0, retryAt - Date.now()))
    );
    return () => window.clearTimeout(timeout);
  }, [retryAt]);
  function clear() {
    setStatus(undefined);
    setError("");
  }
  function report(failure: unknown) {
    setError(recoveryFailure(failure));
    if (!(failure instanceof AuthError)) return;
    setStatus(failure.status);
    if (failure.status === 429 && failure.retryAfter)
      setRetryAt(Date.now() + failure.retryAfter * 1000);
  }
  async function run(action: (signal: AbortSignal) => Promise<void>) {
    if (request.current || retryAt > Date.now()) return;
    const controller = new AbortController();
    request.current = controller;
    setBusy(true);
    clear();
    try {
      await action(controller.signal);
    } catch (failure) {
      if (!controller.signal.aborted) report(failure);
    } finally {
      request.current = undefined;
      if (!controller.signal.aborted) setBusy(false);
    }
  }
  return { run, clear, busy: busy || retryAt > 0, status, error, setError };
}

function AccessNotice({ access }: { access: PasswordSetResponse | EnrollmentResponse }) {
  return (
    <>
      {access.passkeysEnded > 0 && (
        <p>
          {access.passkeysEnded} sign-in{" "}
          {access.passkeysEnded === 1 ? "passkey was" : "passkeys were"} removed. Sign in using a
          method available on this server.
        </p>
      )}
      {access.signInEmail && (
        <p>
          This verified email still has account access: {access.signInEmail}. Contact your
          administrator if you don’t recognize it.
        </p>
      )}
      {access.contentNeedsKey ? (
        <p>
          Encrypted data requires an existing unlock method, such as a recovery key or an unlocked
          device. If your old password unlocked data, replace its stale password slot after
          unlocking with another method.
        </p>
      ) : (
        <p>Your encrypted data stays in place.</p>
      )}
    </>
  );
}

function RecoveryHelp({ setup, forbidden }: { setup: SetupStatusResponse; forbidden: boolean }) {
  const provider = setup.methods.includes("oidc") && setup.oidc;
  return (
    <>
      {provider && (
        <p>For a managed account, ask your identity provider for help restoring access.</p>
      )}
      {setup.methods.includes("forward") && (
        <p>For help with forwarded sign-in, contact your Milestones administrator.</p>
      )}
      {setup.administratorPasswordEnrollment && !forbidden && (
        <p>{messages.administratorPasswordEnrollment}</p>
      )}
      {setup.administratorMfaReset && forbidden && <p>{messages.administratorMfaReset}</p>}
      <p>If you have no supported proof or approved help, account recovery is unavailable.</p>
    </>
  );
}

function CodeForm({
  step,
  busy,
  error,
  resend,
  redeem,
  reset,
}: {
  step: Code;
  busy: boolean;
  error: string;
  resend: () => void;
  redeem: (code: string) => void;
  reset: () => void;
}) {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const interval = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(interval);
  }, []);
  const wait = Math.max(0, Math.ceil((step.resend - now) / 1000));
  const minutes = Math.max(0, Math.ceil((step.expires - now) / 60000));
  return (
    <form
      method="post"
      onSubmit={(event) => {
        event.preventDefault();
        const code = String(new FormData(event.currentTarget).get("code") ?? "");
        event.currentTarget.reset();
        redeem(code);
      }}
    >
      <fieldset disabled={busy}>
        <p>
          If the address is eligible, you'll receive a recovery code and link. Enter the code or
          open the link in your email.
        </p>
        <p>
          {minutes
            ? `The code expires in about ${minutes} min.`
            : "The code has expired. Request a new email."}
        </p>
        <label>
          Recovery Code
          <input name="code" autoComplete="one-time-code" maxLength={24} required />
        </label>
        {error && <p role="alert">{error}</p>}
        <button type="submit" className="primary" disabled={!minutes}>
          Continue
        </button>
        <button type="button" className="control" disabled={wait > 0} onClick={resend}>
          {wait ? `Resend in ${wait}s` : "Resend Email"}
        </button>
        <button type="button" className="text-button" onClick={reset}>
          Use Another Address
        </button>
      </fieldset>
    </form>
  );
}

function PasswordForm({
  busy,
  error,
  minLength,
  onPassword,
}: {
  busy: boolean;
  error: string;
  minLength: number;
  onPassword: (password: string) => void;
}) {
  const [invalid, setInvalid] = useState("");
  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const form = event.currentTarget;
    const fields = new FormData(form);
    const chosen = newPasswordSchema(minLength).safeParse(fields.get("password"));
    if (!chosen.success) {
      setInvalid(chosen.error.issues[0]?.message ?? "Enter a new password.");
      return;
    }
    if (chosen.data !== fields.get("confirmation")) {
      setInvalid("The passwords do not match.");
      return;
    }
    setInvalid("");
    form.reset();
    onPassword(chosen.data);
  }
  return (
    <form method="post" onSubmit={submit} aria-label="Choose a New Password">
      <fieldset disabled={busy}>
        <label>
          New Password
          <input type="password" name="password" autoComplete="new-password" required />
        </label>
        <small>{messages.passwordHelp(minLength)}</small>
        <label>
          Confirm New Password
          <input type="password" name="confirmation" autoComplete="new-password" required />
        </label>
        {(invalid || error) && <p role="alert">{invalid || error}</p>}
        <button type="submit" className="primary">
          Set Password
        </button>
      </fieldset>
    </form>
  );
}

function initialStep(administrator: boolean): Step {
  const incoming = recoveryLanding();
  if (!incoming || "invalid" in incoming) return { kind: "email" };
  return administrator
    ? { kind: "password", token: incoming.token }
    : { kind: "link", token: incoming.token };
}

export default function RecoveryPage({ administrator }: { administrator: boolean }) {
  const revision = useSyncExternalStore(subscribeRecoveryLanding, recoveryLandingRevision);
  const incoming = recoveryLanding();
  const invalid = !!incoming && "invalid" in incoming;
  const { setup, failed, retry } = useSetup(!invalid);
  if (invalid) {
    return (
      <Card title="Link Unavailable">
        <p>Open the original link on the trusted sign-in site or request a new one.</p>
        {back}
      </Card>
    );
  }
  if (!setup) {
    return (
      <Card title="Password Recovery">
        {failed ? (
          <>
            <p role="alert">{messages.unavailable}</p>
            <button type="button" className="control" onClick={retry}>
              {messages.retry}
            </button>
          </>
        ) : (
          <p role="status">{messages.checking}</p>
        )}
        {back}
      </Card>
    );
  }
  return <RecoveryAttempt key={revision} administrator={administrator} setup={setup} />;
}

function RecoveryAttempt({
  administrator,
  setup,
}: {
  administrator: boolean;
  setup: SetupStatusResponse;
}) {
  const [step, setStep] = useState(() => initialStep(administrator));
  return <RecoveryFlow administrator={administrator} setup={setup} step={step} setStep={setStep} />;
}

async function boundProof(proof: Proof): Promise<Proof | undefined> {
  if ("token" in proof) return proof;
  const code = await codeForServer(location.origin, proof.code);
  return code ? { ...proof, code } : undefined;
}

async function redeemCode(signal: AbortSignal, proof: Proof, requests: string[]) {
  const post = recoveryPost(signal);
  if ("token" in proof) return redeemPasswordRecovery(post, proof);
  for (const request of requests) {
    signal.throwIfAborted();
    try {
      return await redeemPasswordRecovery(post, { ...proof, request });
    } catch (error) {
      if (!(error instanceof AuthError && error.code === "INVALID_CODE")) throw error;
    }
  }
  throw new AuthError(401, "The recovery code did not work.", "INVALID_CODE");
}

async function forgetRecoveredAccount(account: string) {
  try {
    if ((await verifiedSessionOwner()) === account) await endSession(account);
  } catch {
    // The next session check also tries to retire this account's locally kept key.
  }
}

function RecoveryFlow({
  administrator,
  setup,
  step,
  setStep,
}: {
  administrator: boolean;
  setup: SetupStatusResponse;
  step: Step;
  setStep: (step: Step) => void;
}) {
  const action = useRecoveryAction();
  const forbidden = action.status === 403;
  const supported = administrator
    ? setup.administratorPasswordEnrollment && step.kind !== "email"
    : setup.passwordRecovery;
  if (setup.needsSetup || !supported || forbidden) {
    return (
      <Card title="Recovery Unavailable">
        {action.error && <p role="alert">{action.error}</p>}
        <RecoveryHelp setup={setup} forbidden={forbidden} />
        {back}
      </Card>
    );
  }

  const send = (email: string) =>
    action.run(async (signal) => {
      const captcha = setup.emailCaptcha ? await solveCaptcha(signal) : undefined;
      const { expiresInSecs, request } = await startPasswordRecovery(recoveryPost(signal), {
        email,
        captcha,
        device: emailDevice(email),
      });
      if (signal.aborted) return;
      const sent = Date.now();
      const earlier = step.kind === "code" && step.email === email ? step.requests : [];
      setStep({
        kind: "code",
        email,
        requests: [request, ...earlier.filter((item) => item !== request)],
        expires: sent + expiresInSecs * 1000,
        resend: sent + 30_000,
      });
    });

  const redeem = (proof: Proof) =>
    action.run(async (signal) => {
      const input = await boundProof(proof);
      if (!input) {
        action.setError("That code didn’t work. Use the code from your latest email.");
        return;
      }
      const response = await redeemCode(signal, input, step.kind === "code" ? step.requests : []);
      if (signal.aborted) return;
      clearRecoveryLanding();
      setStep({ kind: "password", token: response.enrollment, access: response });
      await forgetRecoveredAccount(response.user.id);
    });

  const reset = () => {
    clearRecoveryLanding();
    action.clear();
    setStep({ kind: "email" });
  };

  const enroll = (current: Extract<Step, { kind: "password" }>, password: string) =>
    action.run(async (signal) => {
      const updated = await enrollRecoveryPassword(
        recoveryPost(signal),
        signal,
        current.token,
        password,
        setup.passwordMinLength
      );
      if (signal.aborted) return;
      clearRecoveryLanding();
      setStep({
        kind: "done",
        access: {
          ...updated,
          signInEmail: updated.signInEmail ?? current.access?.signInEmail,
          passkeysEnded: updated.passkeysEnded + (current.access?.passkeysEnded ?? 0),
        },
      });
    });

  switch (step.kind) {
    case "email":
      return (
        <Card key={step.kind} title="Recover Your Password">
          <form
            method="post"
            onSubmit={(event) => {
              event.preventDefault();
              const email = String(new FormData(event.currentTarget).get("email") ?? "");
              void send(email);
            }}
          >
            <fieldset disabled={action.busy}>
              <p>Enter your verified account email address.</p>
              <label>
                Email Address
                <input type="email" name="email" autoComplete="email" required />
              </label>
              {action.error && <p role="alert">{action.error}</p>}
              <button type="submit" className="primary">
                Send Recovery Email
              </button>
            </fieldset>
          </form>
          {back}
        </Card>
      );
    case "code":
      return (
        <Card key={step.kind} title="Check Your Email">
          <CodeForm
            step={step}
            busy={action.busy}
            error={action.error}
            resend={() => void send(step.email)}
            redeem={(code) => void redeem({ email: step.email, code, request: step.requests[0] })}
            reset={reset}
          />
          {back}
        </Card>
      );
    case "link":
      return (
        <Card key={step.kind} title="Continue Password Recovery">
          <p>Continue to redeem your recovery link and choose a new password.</p>
          {action.error && <p role="alert">{action.error}</p>}
          <button
            type="button"
            className="primary"
            disabled={action.busy}
            onClick={() => void redeem({ token: step.token })}
          >
            Continue
          </button>
          <button type="button" className="control" disabled={action.busy} onClick={reset}>
            Request a New Email
          </button>
          {back}
        </Card>
      );
    case "password":
      return (
        <Card key={step.kind} title="Choose a New Password">
          {step.access && (
            <>
              <p>
                Existing sessions were signed out. Your old password still works until you set a new
                one.
              </p>
              <AccessNotice access={step.access} />
            </>
          )}
          {administrator && (
            <p>Use the enrollment link your administrator sent after verifying your identity.</p>
          )}
          <PasswordForm
            busy={action.busy}
            error={action.error}
            minLength={setup.passwordMinLength}
            onPassword={(password) => void enroll(step, password)}
          />
          {!administrator && (
            <button type="button" className="text-button" disabled={action.busy} onClick={reset}>
              Request a New Email
            </button>
          )}
          {back}
        </Card>
      );
    case "done":
      return (
        <Card key={step.kind} title="Password Updated">
          <p role="status">Sign in with your new password and complete any required second step.</p>
          <AccessNotice access={step.access} />
          <a className="primary" href="/">
            Sign In
          </a>
        </Card>
      );
  }
}
