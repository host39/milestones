import { onEncrypted } from "@web/api/browser";
import { messages } from "@web/auth/messages";
import { takeExportKey } from "@web/auth/password";
import { SessionSettings } from "@web/auth/sessions";
import { PageTitle } from "@web/components/Layout/PageTitle";
import { DefaultLoading } from "@web/components/Suspense/DefaultLoading";
import {
  type Account,
  call,
  EncryptionError,
  forgetEncryption,
  forgetSeen,
  isSwitching,
  isUnlocked,
  readStatus,
  readVault,
  requireKey,
  trustServer,
  unlock,
  type Vault,
  wasEncrypted,
  whenSaving,
  whenSwitched,
} from "@web/encryption/client";
import { askSecurityKey, hasSecurityKeys } from "@web/encryption/security-key";
import { EncryptionOff, ServerBehind } from "@web/encryption/warnings";
import { explain, type TypedKind, typedSecret, WayField, wayNames } from "@web/encryption/ways";
import { purgeHome } from "@web/planning/home-cache";
import { KeyRound, LogOut } from "lucide-react";
import { type ReactNode, type SubmitEvent, useCallback, useEffect, useState } from "react";
import { createPortal } from "react-dom";

const logo = new URL("../../../../docs/brand/logo/svg/milestones-icon.svg", import.meta.url).href;

type State =
  | { kind: "open"; encrypted: boolean }
  | { kind: "asking" }
  | { kind: "locked"; vault: Vault }
  /** This browser saw the account encrypted, and the server says that it is not. */
  | { kind: "off"; busy?: boolean }
  /** The server has an older vault than this browser saw. */
  | { kind: "older" }
  | { kind: "failed"; message: string };

type Props = {
  account: Account;
  signOut: () => void;
  recheck: () => void;
  logoutFailed: boolean;
  children: (encrypted: boolean) => ReactNode;
};

function start(account: Account): State {
  if (isUnlocked(account.id)) return { kind: "open", encrypted: true };
  if (wasEncrypted(account)) {
    requireKey(account);
    return { kind: "asking" };
  }
  // The server refuses the first request of an encrypted account, see `onEncrypted`.
  trustServer();
  return { kind: "open", encrypted: false };
}

/** Opens the vault with what is at hand: the kept keys, or the password of this sign-in. */
async function openAlone(account: Account, vault: Vault) {
  const exportKey = takeExportKey(account.username);
  try {
    if (await unlock(account, vault)) return true;
  } catch {
    // The kept keys are of a key that was replaced.
  }
  if (!exportKey || !vault.slots.some(({ kind }) => kind === "password")) return false;
  try {
    return Boolean(await unlock(account, vault, { kind: "password", exportKey }));
  } catch {
    return false;
  }
}

async function ask(account: Account): Promise<State> {
  try {
    const { encrypted } = await readStatus(account.id);
    if (!encrypted) {
      if (wasEncrypted(account)) return { kind: "off" };
      trustServer();
      return { kind: "open", encrypted: false };
    }
    requireKey(account);
    const vault = await readVault();
    if (!vault) throw new Error();
    if (await openAlone(account, vault)) return { kind: "open", encrypted: true };
    return { kind: "locked", vault };
  } catch (error) {
    return { kind: "failed", message: explain(error) };
  }
}

/** Shows an encrypted account only while it is unlocked. */
export function Gate({ account, signOut, recheck, logoutFailed, children }: Props) {
  const { id, name, username } = account;
  const [state, setState] = useState(() => start(account));
  const [round, setRound] = useState(0);
  const [sessions, showSessions] = useState(false);
  const again = useCallback(() => {
    setState({ kind: "asking" });
    setRound((round) => round + 1);
  }, []);
  const asking = state.kind === "asking";

  useEffect(() => {
    onEncrypted(() => {
      // The refusal alone is enough, even if the follow-up status request fails.
      void purgeHome(id);
      if (!isSwitching()) again();
    });
    whenSwitched(() => {
      if (isUnlocked(id)) setState({ kind: "open", encrypted: true });
      else again();
    });
    return () => {
      onEncrypted(undefined);
      whenSwitched(undefined);
    };
  }, [again, id]);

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
        {children(state.encrypted)}
        {state.encrypted && <Saving />}
      </>
    );
  if (state.kind === "asking") return <DefaultLoading label="Unlocking your data…" />;
  return (
    <main className="auth">
      <div className="auth-panel">
        <div className="wordmark">
          <img src={logo} alt="" />
          Milestones
        </div>
        {logoutFailed && <p role="alert">{messages.logoutFailed}</p>}
        {state.kind === "locked" && (
          <Unlock
            account={account}
            vault={state.vault}
            opened={(encrypted) => {
              // Otherwise the server changed its mind, and nothing may be written yet.
              if (encrypted) setState({ kind: "open", encrypted });
              else again();
            }}
            older={() => setState({ kind: "older" })}
          />
        )}
        {state.kind === "off" && (
          <EncryptionOff
            device="browser"
            busy={state.busy}
            confirm={async () => {
              setState({ kind: "off", busy: true });
              try {
                await forgetEncryption(account);
                again();
              } catch {
                setState({ kind: "failed", message: "Could not clear the encrypted cache." });
              }
            }}
          />
        )}
        {state.kind === "older" && (
          <ServerBehind
            device="browser"
            confirm={() => {
              forgetSeen(account);
              again();
            }}
          />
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
        {state.kind === "locked" && (
          <>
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

const typedKinds: TypedKind[] = ["password", "passphrase", "recovery_key"];

/** Asks for one of the vault's ways to unlock. */
export function UnlockForm({
  account,
  vault,
  opened,
  older,
  children,
}: {
  account: Account;
  vault: Vault;
  /** Gets whether the account is encrypted, which the server says. */
  opened: (encrypted: boolean) => void;
  older?: () => void;
  children?: ReactNode;
}) {
  const usable = (kind: string) => vault.slots.some((slot) => slot.kind === kind && !slot.stale);
  const typed = typedKinds.filter(usable);
  const [kind, setKind] = useState(typed[0] ?? "recovery_key");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  async function open(secret: () => ReturnType<typeof typedSecret>, stay: boolean) {
    setBusy(true);
    setError("");
    try {
      const encrypted = await unlock(account, vault, await secret());
      if (stay) await call("stay", true);
      opened(encrypted === true);
    } catch (failure) {
      if (older && failure instanceof EncryptionError && failure.code === "ENCRYPTION_ROLLBACK")
        return older();
      setError(explain(failure));
    } finally {
      setBusy(false);
    }
  }

  function submit(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault();
    const fields = new FormData(event.currentTarget);
    const text = String(fields.get("secret"));
    void open(() => typedSecret(account, kind, text), fields.has("stay"));
  }

  return (
    <form method="post" onSubmit={submit}>
      <fieldset disabled={busy}>
        <WayField kind={kind} autoFocus />
        {children}
        {error && <p role="alert">{error}</p>}
        <button type="submit" className="primary">
          {busy ? "Unlocking…" : "Unlock"}
        </button>
        {usable("security_key") && hasSecurityKeys() && (
          <button
            type="button"
            className="control"
            onClick={(event) => {
              const fields = new FormData(event.currentTarget.form ?? undefined);
              void open(
                async () => ({
                  kind: "security_key",
                  credential: await askSecurityKey(vault),
                }),
                fields.has("stay")
              );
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

function Unlock(props: {
  account: Account;
  vault: Vault;
  opened: (encrypted: boolean) => void;
  older: () => void;
}) {
  return (
    <>
      <PageTitle page="Unlock Your Data" />
      <h1>Unlock Your Data</h1>
      <p>Your data is encrypted. The server can’t open it for you.</p>
      <UnlockForm {...props}>
        <label className="check-row">
          <input type="checkbox" name="stay" />
          Stay Unlocked in This Browser
        </label>
      </UnlockForm>
    </>
  );
}
