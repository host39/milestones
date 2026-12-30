import { vaultResponseSchema } from "@rsauth/contracts";
import { messages } from "@web/auth/messages";
import { takeExportKey } from "@web/auth/password";
import { SessionSettings } from "@web/auth/sessions";
import { PageTitle } from "@web/components/Layout/PageTitle";
import { DefaultLoading } from "@web/components/Suspense/DefaultLoading";
import {
  type Account,
  EncryptionError,
  forgetSeen,
  isUnlocked,
  readVault,
  startOver,
  unlock,
  type Vault,
  whenSaving,
  whenSwitched,
} from "@web/encryption/client";
import { askSecurityKey, hasSecurityKeys } from "@web/encryption/security-key";
import { explain, type TypedKind, typedSecret, WayField, wayNames } from "@web/encryption/ways";
import { KeyRound, LogOut } from "lucide-react";
import { type ReactNode, type SubmitEvent, useCallback, useEffect, useState } from "react";
import { createPortal } from "react-dom";

const typedKinds: TypedKind[] = ["password", "passphrase", "recovery_key"];
const lostServerKey =
  "The server lost its vault key. Use a device that can still open this account to restore server access, or ask your administrator to restore the server key.";

type State =
  | { kind: "open" }
  | { kind: "asking" }
  | { kind: "locked"; vault: Vault }
  | { kind: "serverKeyLost"; vault: Vault }
  | { kind: "older"; vault: Vault }
  | { kind: "startedOver" }
  | { kind: "failed"; message: string };

type Props = {
  account: Account;
  signOut: () => void;
  recheck: () => void;
  logoutFailed: boolean;
  children: ReactNode;
};

async function recoverServerKey(): Promise<State> {
  const { data: vault } = vaultResponseSchema.safeParse(await readVault());
  if (
    vault?.slots.some(({ kind }) => kind === "server") &&
    vault.slots.some(
      ({ kind, stale }) =>
        !stale &&
        (kind === "security_key" ? hasSecurityKeys() : typedKinds.some((way) => way === kind))
    )
  ) {
    // The displayed slots are hints. Device.open must verify the live header with the secret.
    return { kind: "serverKeyLost", vault };
  }
  return { kind: "failed", message: lostServerKey };
}

async function askLocked(account: Account, exportKey?: string): Promise<State> {
  const vault = await readVault();
  if (!vault) throw new Error("This account’s vault changed. Try again.");
  if (exportKey && vault.slots.some(({ kind, stale }) => kind === "password" && !stale)) {
    try {
      await unlock(account, vault, { kind: "password", exportKey });
      return { kind: "open" };
    } catch (error) {
      if (
        !(error instanceof EncryptionError) ||
        !["WRONG_SECRET", "STALE_PASSWORD"].includes(error.code)
      )
        throw error;
    }
  }
  return { kind: "locked", vault };
}

function needsRestoreReview(error: unknown): error is EncryptionError {
  return (
    error instanceof EncryptionError &&
    (error.code === "ENCRYPTION_ROLLBACK" || error.code === "ENCRYPTION_UNPROVEN")
  );
}

async function reviewVault(error: EncryptionError): Promise<State> {
  const { data: vault } = vaultResponseSchema.safeParse(await readVault().catch(() => undefined));
  return vault && !vault.slots.some(({ kind }) => kind === "server")
    ? { kind: "older", vault }
    : { kind: "failed", message: explain(error) };
}

async function ask(account: Account): Promise<State> {
  const exportKey = takeExportKey(account.username);
  try {
    try {
      await unlock(account);
      return { kind: "open" };
    } catch (error) {
      if (!(error instanceof EncryptionError)) throw error;
      switch (error.code) {
        case "SERVER_KEY_LOST":
          return await recoverServerKey();
        case "ENCRYPTION_LOCKED":
          return await askLocked(account, exportKey);
      }
      throw error;
    }
  } catch (error) {
    if (error instanceof EncryptionError && error.code === "ENCRYPTION_STARTED_OVER")
      return { kind: "startedOver" };
    if (needsRestoreReview(error)) return reviewVault(error);
    return { kind: "failed", message: explain(error) };
  }
}

/** Shows an encrypted account only while it is unlocked. */
export function Gate({ account, signOut, recheck, logoutFailed, children }: Props) {
  const { id, name, username } = account;
  const [state, setState] = useState<State>(() => ({ kind: isUnlocked(id) ? "open" : "asking" }));
  const [round, setRound] = useState(0);
  const [sessions, showSessions] = useState(false);
  const [starting, setStarting] = useState(false);
  const again = useCallback(() => {
    setState({ kind: "asking" });
    setRound((round) => round + 1);
  }, []);
  const asking = state.kind === "asking";

  useEffect(() => {
    whenSwitched(again);
    return () => whenSwitched(undefined);
  }, [again]);

  // biome-ignore lint/correctness/useExhaustiveDependencies: `round` asks again
  useEffect(() => {
    if (!asking) return;
    let active = true;
    void ask({ id, name, username }).then((next) => {
      if (active) setState(next);
    });
    return () => {
      active = false;
    };
  }, [asking, round, id, name, username]);

  if (state.kind === "open")
    return (
      <>
        {children}
        <Saving />
      </>
    );
  if (state.kind === "asking") return <DefaultLoading label="Unlocking your data…" />;
  return (
    <main className="auth">
      <div className="auth-panel">
        <div className="wordmark">
          <span className="logo" aria-hidden />
          Milestones
        </div>
        {logoutFailed && <p role="alert">{messages.logoutFailed}</p>}
        {state.kind === "locked" &&
          (starting ? (
            <ConfirmStartOver
              title="Start Over"
              action="Delete Data and Start Over"
              end={() => setStarting(false)}
              confirm={async () => {
                await startOver(account, state.vault.kid);
                setStarting(false);
                again();
              }}
            >
              <p>
                This deletes the account’s planning records and ends its outgoing shares on this
                server. Keep a backup before you start over.
              </p>
            </ConfirmStartOver>
          ) : (
            <Unlock
              account={account}
              vault={state.vault}
              opened={() => setState({ kind: "open" })}
              review={async (error) => setState(await reviewVault(error))}
            />
          ))}
        {state.kind === "startedOver" && (
          <ConfirmStartOver
            title="This Account Started Over"
            action="Open the New Vault"
            confirm={async () => {
              await forgetSeen(account);
              again();
            }}
          >
            <p>
              Continue if you started over on another device. This browser can then open the new
              vault.
            </p>
          </ConfirmStartOver>
        )}
        {state.kind === "serverKeyLost" && (
          <>
            <PageTitle page="Unlock Your Data" />
            <h1>Unlock Your Data</h1>
            <p>
              The server lost its vault key. Unlock with a saved method, then choose Restore Server
              Access in Settings → Encryption.
            </p>
            <UnlockForm
              account={account}
              vault={state.vault}
              opened={() => setState({ kind: "open" })}
            />
          </>
        )}
        {state.kind === "older" && (
          <>
            <PageTitle page="Review Restored Data" />
            <h1>Review Restored Data</h1>
            <p>
              This browser couldn’t verify the server’s vault or sharing history. Confirm with the
              administrator that a backup was restored before unlocking it.
            </p>
            <p>
              The older database may be missing later work and shares. This browser keeps its
              earlier shared copies locally until you sign out.
            </p>
            <UnlockForm
              account={account}
              vault={state.vault}
              reviewRestore
              opened={() => setState({ kind: "open" })}
            >
              <label className="check-row">
                <input type="checkbox" required /> The administrator confirmed the restore
              </label>
            </UnlockForm>
          </>
        )}
        {state.kind === "failed" && (
          <>
            <PageTitle page="Unlock Your Data" />
            <p role="alert">{state.message}</p>
            <button type="button" className="control" onClick={again}>
              {messages.retry}
            </button>
          </>
        )}
        {state.kind === "locked" && !starting && (
          <>
            <button type="button" className="text-button" onClick={() => setStarting(true)}>
              Start Over
            </button>
            <button type="button" className="control" onClick={() => showSessions(true)}>
              Active Sessions
            </button>
            {sessions && (
              <SessionSettings owner={id} expire={recheck} close={() => showSessions(false)} />
            )}
          </>
        )}
        <button type="button" className="text-button" onClick={signOut}>
          <LogOut size={16} aria-hidden /> {messages.signOut}
        </button>
      </div>
    </main>
  );
}

/** Fetch does not report bytes delivered. Keep the indicator until the server answers. */
function Saving() {
  const [size, setSize] = useState(0);
  useEffect(() => whenSaving(setSize), []);
  if (!size) return null;
  const dialogs = document.querySelectorAll("dialog[open]");
  return createPortal(
    <div className="toast" role="status">
      <progress aria-label="Saving encrypted changes" className="w-16" />
      Saving encrypted changes ({Math.ceil(size / 1024).toLocaleString()} KiB)…
    </div>,
    dialogs[dialogs.length - 1] ?? document.body
  );
}

/** Asks for one of the vault's ways to unlock. */
export function UnlockForm({
  account,
  vault,
  opened,
  reviewRestore = false,
  review,
  children,
}: {
  account: Account;
  vault: Vault;
  opened: () => void;
  reviewRestore?: boolean;
  review?: (error: EncryptionError) => Promise<void>;
  children?: ReactNode;
}) {
  const usable = (kind: string) => vault.slots.some((slot) => slot.kind === kind && !slot.stale);
  const typed = typedKinds.filter(usable);
  const [kind, setKind] = useState(typed[0] ?? "recovery_key");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  async function open(secret: () => ReturnType<typeof typedSecret>) {
    setBusy(true);
    setError("");
    try {
      await unlock(account, vault, await secret(), reviewRestore);
      opened();
    } catch (failure) {
      if (review && needsRestoreReview(failure)) await review(failure);
      else setError(explain(failure));
    } finally {
      setBusy(false);
    }
  }

  function submit(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault();
    const fields = new FormData(event.currentTarget);
    const text = String(fields.get("secret"));
    void open(() => typedSecret(account, kind, text));
  }

  return (
    <form method="post" onSubmit={submit}>
      <fieldset disabled={busy}>
        {typed.length > 0 && <WayField kind={kind} autoFocus />}
        {children}
        {error && <p role="alert">{error}</p>}
        {typed.length > 0 && (
          <button type="submit" className="primary">
            {busy ? "Unlocking…" : "Unlock"}
          </button>
        )}
        {usable("security_key") && hasSecurityKeys() && (
          <button
            type="button"
            className="control"
            onClick={({ currentTarget }) => {
              const consent = currentTarget.form?.querySelector<HTMLInputElement>(
                'input[type="checkbox"][required]'
              );
              if (reviewRestore && !consent?.reportValidity()) return;
              void open(async () => ({
                kind: "security_key",
                credential: await askSecurityKey(vault),
              }));
            }}
          >
            <KeyRound size={16} aria-hidden /> Use a Security Key
          </button>
        )}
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
  );
}

function ConfirmStartOver({
  title,
  action,
  confirm,
  end,
  children,
}: {
  title: string;
  action: string;
  confirm: () => Promise<void>;
  end?: () => void;
  children: ReactNode;
}) {
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<string>();
  return (
    <>
      <PageTitle page={title} />
      <h1>{title}</h1>
      {children}
      {failure && <p role="alert">{failure}</p>}
      <button
        className="control"
        type="button"
        disabled={busy}
        onClick={() => {
          setBusy(true);
          void confirm()
            .catch((error: unknown) => setFailure(explain(error)))
            .finally(() => setBusy(false));
        }}
      >
        {action}
      </button>
      {end && (
        <button className="text-button" type="button" disabled={busy} onClick={end}>
          Cancel
        </button>
      )}
    </>
  );
}

function Unlock(props: {
  account: Account;
  vault: Vault;
  opened: () => void;
  review: (error: EncryptionError) => Promise<void>;
}) {
  return (
    <>
      <PageTitle page="Unlock Your Data" />
      <h1>Unlock Your Data</h1>
      <p>Your data is encrypted. The server can’t open it for you.</p>
      <UnlockForm {...props} />
    </>
  );
}
