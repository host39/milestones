import {
  newPasswordSchema,
  opaqueRegisterFinishRequestSchema,
  opaqueRegisterStartRequestSchema,
  type SetupStatusResponse,
} from "@rsauth/contracts";
import { AuthError, explain } from "@web/auth/api";
import { ForwardSignIn } from "@web/auth/forward-sign-in";
import { messages, withPasswordRecovery } from "@web/auth/messages";
import { oidcStart } from "@web/auth/oidc-paths";
import { authenticate, type Challenge } from "@web/auth/password";
import { passwordRecoveryPath } from "@web/auth/recovery-paths";
import { Verification } from "@web/auth/verification";
import { PageTitle } from "@web/components/Layout/PageTitle";
import { useInstall } from "@web/pwa/controls";
import { type ReactNode, type SubmitEvent, useEffect, useRef, useState } from "react";

type Props = {
  setup: SetupStatusResponse;
  onSignedIn: () => void;
};

function validate(username: string, displayName: string, password: string, minLength: number) {
  const results = [
    opaqueRegisterStartRequestSchema.shape.username.safeParse(username),
    opaqueRegisterFinishRequestSchema.shape.displayName.safeParse(displayName),
    newPasswordSchema(minLength).safeParse(password),
  ];
  return results.find((result) => !result.success)?.error.issues[0].message;
}

function InstallAction() {
  const install = useInstall();
  return install ? (
    <button type="button" className="control" onClick={install}>
      Install Milestones
    </button>
  ) : null;
}

function PasswordRecoveryAction({ setup }: { setup: SetupStatusResponse }) {
  if (setup.passwordRecovery) return <a href={passwordRecoveryPath}>Forgot password?</a>;
  if (setup.administratorPasswordEnrollment)
    return <p>{messages.administratorPasswordEnrollment}</p>;
  return null;
}

export function SignIn(props: Props) {
  const { setup } = props;
  const oidc = !setup.needsSetup && setup.methods.includes("oidc") ? setup.oidc : undefined;
  const forward = setup.methods.includes("forward");
  const alternative =
    oidc || forward ? (
      <>
        {oidc && (
          <a className="control" href={oidcStart}>
            Sign In with {oidc.name}
          </a>
        )}
        {forward && <ForwardSignIn needsSetup={setup.needsSetup} onSignedIn={props.onSignedIn} />}
      </>
    ) : null;
  if (setup.methods.includes("password")) {
    return (
      <>
        <PasswordSignIn
          {...props}
          alternative={
            setup.needsSetup ? null : (
              <>
                <PasswordRecoveryAction setup={setup} />
                {alternative}
              </>
            )
          }
        />
        {setup.needsSetup && alternative}
      </>
    );
  }
  if (!alternative) return <p role="alert">{messages.unsupported}</p>;
  const title = setup.needsSetup ? messages.first : messages.signIn;
  return (
    <>
      <PageTitle page={title} />
      <h1>{title}</h1>
      {alternative}
      {oidc && <p>For help signing in, contact {oidc.name}.</p>}
      {forward && <p>For help with forwarded sign-in, contact your Milestones administrator.</p>}
      <InstallAction />
    </>
  );
}

function PasswordSignIn({ setup, onSignedIn, alternative }: Props & { alternative: ReactNode }) {
  const [register, setRegister] = useState(setup.needsSetup);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [challenge, setChallenge] = useState<Challenge>();
  const mounted = useRef(false);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  useEffect(() => challenge?.close, [challenge]);

  async function submit(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault();
    const form = event.currentTarget;
    const fields = new FormData(form);
    const username = String(fields.get("username")).trim();
    const password = String(fields.get("password"));
    const displayName = String(fields.get("displayName")).trim();
    const setupToken = fields.get("setupToken")?.toString().trim();
    const invalid = register && validate(username, displayName, password, setup.passwordMinLength);
    if (invalid) {
      setError(invalid);
      return;
    }
    form.reset();
    setError("");
    setBusy(true);
    try {
      const pending = await authenticate(
        username,
        password,
        register ? { displayName, setupToken } : undefined
      );
      if (!pending) onSignedIn();
      else if (mounted.current) setChallenge(pending);
      else pending.close();
    } catch (caught) {
      const error = explain(caught);
      const passwordDenied =
        !register &&
        caught instanceof AuthError &&
        (caught.code === "INVALID_CREDENTIALS" || caught.code === "ACCOUNT_LOCKED");
      setError(withPasswordRecovery(error, passwordDenied && setup.passwordRecovery));
    } finally {
      setBusy(false);
    }
  }

  if (challenge)
    return (
      <Verification
        challenge={challenge}
        onSignedIn={onSignedIn}
        administratorMfaReset={setup.administratorMfaReset}
        accessTokenChoice={setup.accessTokenChoice}
        cancel={(reason) => {
          setChallenge(undefined);
          setError(reason);
        }}
      />
    );
  const title = setup.needsSetup ? messages.first : register ? messages.create : messages.signIn;

  return (
    <>
      <PageTitle page={title} />
      <h1>{title}</h1>
      {setup.needsSetup && <p>{messages.firstHelp}</p>}
      <form key={title} method="post" onSubmit={submit}>
        <fieldset disabled={busy}>
          {register && (
            <label>
              {messages.name}
              <input name="displayName" autoComplete="name" required />
            </label>
          )}
          <label>
            {messages.username}
            <input
              name="username"
              autoComplete="username"
              autoCapitalize="none"
              spellCheck={false}
              required
            />
          </label>
          <label>
            {messages.password}
            <input
              name="password"
              type="password"
              autoComplete={register ? "new-password" : "current-password"}
              required
              aria-describedby={register ? "policy" : undefined}
            />
          </label>
          {register && <small id="policy">{messages.passwordHelp(setup.passwordMinLength)}</small>}
          {setup.needsSetup && (
            <label>
              {messages.setup}
              <input name="setupToken" type="password" autoComplete="off" required />
            </label>
          )}
          {error && <p role="alert">{error}</p>}
          <button type="submit" className="primary">
            {busy ? messages.working : title}
          </button>
          {!setup.needsSetup && setup.registration !== "off" && (
            <button
              type="button"
              className="text-button"
              onClick={() => {
                setRegister(!register);
                setError("");
              }}
            >
              {register ? messages.signIn : messages.create}
            </button>
          )}
        </fieldset>
      </form>
      {!register && alternative}
      <InstallAction />
    </>
  );
}
