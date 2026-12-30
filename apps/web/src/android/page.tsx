import { Wordmark } from "@web/android/account";
import {
  type Account,
  type Connection,
  code,
  connect,
  logout,
  message,
  openPasswordRecovery,
  restore,
  signIn,
  signInOidc,
} from "@web/android/api";
import { Reader } from "@web/android/reader";
import { Unlock } from "@web/android/unlock";
import { messages } from "@web/auth/messages";
import { PageTitle } from "@web/components/Layout/PageTitle";
import { type SubmitEvent, useCallback, useEffect, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { useNavigate } from "react-router-dom";

function accountKey({ origin, owner }: Account) {
  return `${origin}/${owner}`;
}

function session(connection?: Connection) {
  return connection && "owner" in connection ? { account: connection } : { guest: connection };
}

function ProviderSignIn({
  origin,
  provider,
  accounts = [],
  busy,
  password,
  update,
}: {
  origin: string;
  provider: string;
  accounts?: { id: string; name: string }[];
  busy: boolean;
  password: boolean;
  update: (action: () => Promise<Account>) => Promise<void>;
}) {
  const [providerAccount, setProviderAccount] = useState("");
  const [providerName, setProviderName] = useState("");
  const selectedProvider =
    providerAccount === "new" || accounts.some(({ id }) => id === providerAccount)
      ? providerAccount
      : accounts[0]?.id;
  return (
    <>
      {accounts.length > 0 && (
        <label>
          Account on this device
          <select
            value={selectedProvider}
            onChange={(event) => setProviderAccount(event.currentTarget.value)}
          >
            {accounts.map(({ id, name }) => (
              <option key={id} value={id}>
                {name}
              </option>
            ))}
            <option value="new">Add Another Account</option>
          </select>
        </label>
      )}
      {selectedProvider === "new" && (
        <label>
          Name for this account on this device
          <input
            value={providerName}
            maxLength={64}
            onChange={(event) => setProviderName(event.currentTarget.value)}
          />
        </label>
      )}
      <button
        type="button"
        className={password ? "control" : "primary"}
        disabled={selectedProvider === "new" && !providerName.trim()}
        onClick={() => {
          const choice =
            selectedProvider === "new"
              ? { name: providerName.trim() }
              : selectedProvider
                ? { account: selectedProvider }
                : undefined;
          void update(() => signInOidc(origin, choice));
        }}
      >
        {busy ? messages.working : `Sign In With ${provider}`}
      </button>
    </>
  );
}

function SignInForm({
  title,
  guest,
  busy,
  retry,
  update,
  changeServer,
}: {
  title: string;
  guest: Exclude<Connection, Account>;
  busy: boolean;
  retry: () => void;
  update: (
    action: () => Promise<Connection>,
    clear?: boolean,
    recovery?: Pick<Exclude<Connection, Account>, "passwordRecovery" | "administratorMfaReset">
  ) => Promise<void>;
  changeServer: () => void;
}) {
  const [recoveryError, setRecoveryError] = useState("");
  const password = guest.password !== false;
  function submit(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault();
    const form = event.currentTarget;
    const fields = new FormData(form);
    const origin = guest.origin;
    if (!origin) return void update(() => connect(String(fields.get("origin")).trim()));
    form.reset();
    void update(
      () => signIn(origin, String(fields.get("username")).trim(), String(fields.get("password"))),
      false,
      guest
    );
  }

  return (
    <>
      <h1>{title}</h1>
      {guest.localOnly && (
        <p role="alert">Signed out on this device. Couldn’t confirm server sign-out.</p>
      )}
      <form key={title} method="post" onSubmit={submit}>
        <fieldset disabled={busy}>
          {guest.origin && <p>{guest.origin}</p>}
          {guest.origin && guest.loginUnavailable && (
            <>
              <p role="alert">Couldn’t load sign-in options for this server.</p>
              <button type="button" className="control" onClick={retry}>
                {messages.retry}
              </button>
            </>
          )}
          {guest.origin ? (
            password && (
              <>
                <label>
                  Username
                  <input
                    name="username"
                    autoComplete="username"
                    autoCapitalize="none"
                    spellCheck={false}
                    required
                  />
                </label>
                <label>
                  Password
                  <input name="password" type="password" autoComplete="current-password" required />
                </label>
              </>
            )
          ) : (
            <label>
              Server URL
              <input
                name="origin"
                type="url"
                autoCapitalize="none"
                spellCheck={false}
                placeholder="https://milestones.example.com"
                required
              />
            </label>
          )}
          {(!guest.origin || password) && (
            <button type="submit" className="primary">
              {busy ? messages.working : title}
            </button>
          )}
          {guest.origin && guest.passwordRecovery && (
            <button
              type="button"
              className="text-button"
              onClick={() => {
                if (!guest.origin) return;
                setRecoveryError("");
                void openPasswordRecovery(guest.origin).catch((error: unknown) =>
                  setRecoveryError(message(error))
                );
              }}
            >
              Forgot password?
            </button>
          )}
          {recoveryError && <p role="alert">{recoveryError}</p>}
          {guest.origin && guest.oidc && (
            <ProviderSignIn
              key={guest.origin}
              origin={guest.origin}
              provider={guest.oidc}
              accounts={guest.providerAccounts}
              busy={busy}
              password={password}
              update={update}
            />
          )}
          {guest.origin && (
            <button type="button" className="text-button" onClick={changeServer}>
              Change Server
            </button>
          )}
        </fieldset>
      </form>
      {guest.origin && !guest.passwordRecovery && guest.administratorPasswordEnrollment && (
        <p>{messages.administratorPasswordEnrollment}</p>
      )}
    </>
  );
}

export default function Android() {
  const [connection, setConnection] = useState<Connection>();
  const { account, guest } = session(connection);
  const [busy, setBusy] = useState(true);
  const [error, setError] = useState("");
  const [hidden, setHidden] = useState(document.hidden);
  const version = useRef(0);
  const navigate = useNavigate();

  const locked = account && account.encryption.state !== "unlocked";

  const opened = account && accountKey(account);
  const lastOpened = useRef<string | undefined>(undefined);
  useEffect(() => {
    if (!opened) return;
    // Another account must not open the address the last one left behind.
    if (lastOpened.current && lastOpened.current !== opened) navigate("/", { replace: true });
    lastOpened.current = opened;
  }, [opened, navigate]);

  const update = useCallback(
    async (
      action: () => Promise<Connection>,
      clear = false,
      recovery?: { passwordRecovery?: boolean; administratorMfaReset?: boolean }
    ) => {
      const current = ++version.current;
      if (clear) setConnection(undefined);
      setBusy(true);
      setError("");
      try {
        const result = await action();
        if (current === version.current) setConnection(result);
      } catch (caught) {
        if (current !== version.current) return;
        if (code(caught) === "DENIED") setConnection({});
        setError(message(caught, recovery?.passwordRecovery, recovery?.administratorMfaReset));
      } finally {
        if (current === version.current) setBusy(false);
      }
    },
    []
  );

  useEffect(() => {
    void update(restore);
    return () => {
      version.current++;
    };
  }, [update]);

  const recheck = useCallback(() => void update(restore, true), [update]);
  const verify = useCallback(() => void update(restore), [update]);
  useEffect(() => {
    const hide = () => flushSync(() => setHidden(true));
    const visible = () => {
      if (document.hidden) return hide();
      // Coming back with a copied passphrase must not start the unlock screen over.
      if (account && Date.now() >= account.expires) recheck();
      else if (account && !locked) verify();
      setHidden(false);
    };
    const show = (event: PageTransitionEvent) => {
      if (event.persisted) visible();
    };
    const timer =
      account && !hidden
        ? window.setTimeout(
            () => (Date.now() >= account.expires ? recheck() : verify()),
            Math.min(2147483647, Math.max(0, account.expires - Date.now()))
          )
        : undefined;
    document.addEventListener("visibilitychange", visible);
    window.addEventListener("pagehide", hide);
    window.addEventListener("pageshow", show);
    return () => {
      window.clearTimeout(timer);
      document.removeEventListener("visibilitychange", visible);
      window.removeEventListener("pagehide", hide);
      window.removeEventListener("pageshow", show);
    };
  }, [account, hidden, locked, recheck, verify]);

  const signOut = () => {
    navigate("/", { replace: true });
    void update(logout, true);
  };
  const title = guest?.origin ? messages.signIn : "Connect to Server";
  const auth = (
    <main className="auth">
      <PageTitle page={title} />
      <div className="auth-panel">
        <Wordmark />
        {error && <p role="alert">{error}</p>}
        {!guest ? (
          busy || hidden ? (
            <p role="status">{messages.checking}</p>
          ) : (
            <>
              <button type="button" className="control" onClick={verify}>
                {messages.retry}
              </button>
              <button type="button" className="text-button" onClick={signOut}>
                {messages.signOut}
              </button>
            </>
          )
        ) : (
          <SignInForm
            title={title}
            guest={guest}
            busy={busy}
            retry={verify}
            update={update}
            changeServer={() => {
              setError("");
              setConnection({});
            }}
          />
        )}
      </div>
    </main>
  );
  if (!account) return auth;
  if (locked)
    return <Unlock account={account} opened={setConnection} recheck={recheck} signOut={signOut} />;
  return (
    <Reader
      key={accountKey(account)}
      account={account}
      signOut={signOut}
      recheck={recheck}
      verify={verify}
      checking={busy || error || hidden ? auth : null}
    />
  );
}
