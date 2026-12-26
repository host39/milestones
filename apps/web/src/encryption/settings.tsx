import { SessionList } from "@web/auth/sessions";
import {
  type Account,
  call,
  type RetainedGoalAttachment,
  replaceKey,
  type Slot,
  saveRetainedGoalAttachment,
  type Vault,
  type Way,
} from "@web/encryption/client";
import { createSecurityKey, hasSecurityKeys } from "@web/encryption/security-key";
import { explain, typedWay, WayField, wayNames } from "@web/encryption/ways";
import { SectionStatus } from "@web/planning/task-section";
import { Modal } from "@web/workspace/controls";
import { Copy, Trash2 } from "lucide-react";
import { type ReactNode, type SubmitEvent, useCallback, useEffect, useState } from "react";

type Props = {
  account: Account;
  expire: () => void;
  close: () => void;
};
type Work = (work: () => Promise<void>) => void;

/** One piece of work at a time, with its error. */
function useWork() {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const run: Work = (work) => {
    setBusy(true);
    setError("");
    void work()
      .catch((failure: unknown) => setError(explain(failure)))
      .finally(() => setBusy(false));
  };
  return { busy, error, run };
}

export function EncryptionSettings({ account, expire, close }: Props) {
  const [vault, setVault] = useState<Vault | "failed">();
  const load = useCallback(async () => {
    try {
      setVault(await call("vault"));
    } catch {
      setVault("failed");
    }
  }, []);
  useEffect(() => void load(), [load]);

  return (
    <Modal title="Data Encryption" variant="small-dialog" close={close}>
      <div className="dialog-form">
        {!vault || vault === "failed" ? (
          <SectionStatus data={vault} name="encryption" retry={() => void load()} />
        ) : (
          <Manage account={account} vault={vault} reload={load} expire={expire} />
        )}
      </div>
    </Modal>
  );
}

/** Asks for the ways to unlock a new key, and shows its recovery key. */
function NewKey({
  account,
  action,
  working,
  save,
  reviewSessions,
}: {
  account: Account;
  action: string;
  working: string;
  save: (ways: Way[]) => Promise<void>;
  reviewSessions?: () => void;
}) {
  const [kind, setKind] = useState<"password" | "passphrase">("password");
  const [recovery, setRecovery] = useState<{ key: string; way: Way }>();
  const { busy, error, run } = useWork();
  const alert = error && <p role="alert">{error}</p>;

  if (recovery) {
    const { key, way } = recovery;
    const ending = key.slice(-4);
    return (
      <form
        className="dialog-section"
        onSubmit={(event: SubmitEvent<HTMLFormElement>) => {
          event.preventDefault();
          run(() => save([way, { kind: "recovery_key", label: "", key }]));
        }}
      >
        <p>
          This recovery key unlocks your data when you forget everything else. Write it down or keep
          it in a password manager. <strong>It is shown only now.</strong>
        </p>
        <output className="recovery-key">{key}</output>
        <button
          type="button"
          className="control"
          onClick={() => void navigator.clipboard.writeText(key).catch(() => undefined)}
        >
          <Copy size={15} aria-hidden /> Copy Recovery Key
        </button>
        <label>
          Last 4 Characters of Your Recovery Key
          <input
            autoCapitalize="characters"
            autoComplete="off"
            spellCheck={false}
            required
            onChange={({ currentTarget }) => {
              const matches = currentTarget.value.trim().toUpperCase() === ending.toUpperCase();
              currentTarget.setCustomValidity(matches ? "" : "Type the end of the key above.");
            }}
            disabled={busy}
          />
        </label>
        {alert}
        {busy && <p role="status">{working}</p>}
        <button type="submit" className="primary" disabled={busy}>
          {action}
        </button>
      </form>
    );
  }
  return (
    <form
      className="dialog-section"
      onSubmit={(event: SubmitEvent<HTMLFormElement>) => {
        event.preventDefault();
        const text = String(new FormData(event.currentTarget).get("secret"));
        run(async () => {
          const way = await typedWay(account, kind, text);
          setRecovery({ key: await call("newRecoveryKey"), way });
        });
      }}
    >
      {reviewSessions && (
        <button type="button" className="control" disabled={busy} onClick={reviewSessions}>
          Review and End Sessions
        </button>
      )}
      <label>
        Unlock with
        <select
          value={kind}
          disabled={busy}
          onChange={({ currentTarget }) =>
            setKind(currentTarget.value === "password" ? "password" : "passphrase")
          }
        >
          <option value="password">My Sign-in Password</option>
          <option value="passphrase">A Separate Passphrase</option>
        </select>
      </label>
      <WayField kind={kind} isNew />
      <p className="hint">
        {kind === "password"
          ? "Signing in then unlocks your data too. The server never learns your password."
          : "Use at least 12 characters. You type it after each sign-in."}
      </p>
      {alert}
      <button type="submit" className="primary" disabled={busy}>
        {busy ? "Please Wait…" : "Next"}
      </button>
    </form>
  );
}

type Adding = "password" | "passphrase" | "security_key";

function Manage({
  account,
  vault,
  reload,
  expire,
}: {
  account: Account;
  vault: Vault;
  reload: () => Promise<void>;
  expire: () => void;
}) {
  const [step, setStep] = useState<"replace" | "sessions" | "private" | "retained" | Adding>();
  const { busy, error, run } = useWork();
  const back = () => setStep(undefined);
  const alert = error && <p role="alert">{error}</p>;

  if (step === "sessions")
    return (
      <SessionList
        owner={account.id}
        expire={expire}
        close={() => setStep("replace")}
        backLabel="Back to Key Replacement"
      />
    );
  if (step === "replace")
    return (
      <Step back={back}>
        <p>
          This replaces your account key. You’ll need to unlock your other devices again and add
          your security keys again. A lost device can’t read what is new, but its session stays
          open. End it before you continue.
        </p>
        <p>
          <strong>Your sharing code changes.</strong> Everybody you share with has to compare it
          with you again. Until then they don’t see what is new in shared work.
        </p>
        <NewKey
          account={account}
          action="Replace Key"
          reviewSessions={() => setStep("sessions")}
          working="Replacing your key… Keep this page open."
          save={async (ways) => {
            await replaceKey(ways);
            back();
            await reload();
          }}
        />
      </Step>
    );
  if (step === "private")
    return (
      <Step back={back}>
        <p>
          Save two different ways to unlock your data. If you lose both, your data needs a copy you
          already unlocked or backed up.
        </p>
        <NewKey
          account={account}
          action="Only My Devices Can Open It"
          working="Replacing your data and sharing keys… Keep this page open."
          save={async (ways) => {
            await call("onlyMyDevices", ways);
            back();
            await reload();
          }}
        />
      </Step>
    );
  if (step === "retained") return <RetainedFiles back={back} />;
  if (step)
    return (
      <Step back={back}>
        <AddWay
          account={account}
          vault={vault}
          kind={step}
          added={() => {
            back();
            void reload();
          }}
        />
      </Step>
    );

  const server = vault.slots.some(({ kind }) => kind === "server");
  const ways = vault.slots.filter(({ kind }) => kind !== "server");
  const kinds = ways.map(({ kind }) => kind);
  return (
    <>
      <fieldset disabled={busy}>
        <legend>Who can open my data</legend>
        <label className="check-row">
          <input
            type="radio"
            name="data-access"
            checked={server}
            onChange={() =>
              run(async () => {
                await call("openToServer");
                await reload();
              })
            }
          />{" "}
          The server can open my data
        </label>
        <label className="check-row">
          <input
            type="radio"
            name="data-access"
            checked={!server}
            onChange={() => setStep("private")}
          />
          Only my devices can open it
        </label>
      </fieldset>
      {alert}
      {server && vault.slots.some(({ kind, stale }) => kind === "server" && stale) && (
        <button
          type="button"
          className="control"
          disabled={busy}
          onClick={() =>
            run(async () => {
              await call("restoreServerKey");
              await reload();
            })
          }
        >
          Restore Server Access
        </button>
      )}
      {!server && (
        <>
          <p>Ways to unlock your data</p>
          <ul className="people-list" aria-label="Ways to Unlock">
            {ways.map((slot) => (
              <WayRow
                key={slot.id}
                slot={slot}
                removable={
                  ways.length > 2 &&
                  (slot.kind !== "recovery_key" ||
                    kinds.filter((kind) => kind === "recovery_key").length > 1)
                }
                busy={busy}
                renew={() => setStep("password")}
                remove={() =>
                  run(async () => {
                    await call("removeWay", slot.id);
                    await reload();
                  })
                }
              />
            ))}
          </ul>
          <div className="key-actions">
            {!kinds.includes("password") && (
              <button type="button" className="control" onClick={() => setStep("password")}>
                Add Password
              </button>
            )}
            <button type="button" className="control" onClick={() => setStep("passphrase")}>
              Add Passphrase
            </button>
            {hasSecurityKeys() && (
              <button type="button" className="control" onClick={() => setStep("security_key")}>
                Add Security Key
              </button>
            )}
          </div>
          <div className="key-actions">
            <button
              type="button"
              className="control"
              disabled={busy}
              onClick={() => setStep("retained")}
            >
              Files From Deleted Goals
            </button>
            <button type="button" className="control" onClick={() => setStep("replace")}>
              Replace Key
            </button>
          </div>
        </>
      )}
      {server && (
        <button type="button" className="control" onClick={() => setStep("retained")}>
          Files From Deleted Goals
        </button>
      )}
    </>
  );
}

function RetainedFiles({ back }: { back: () => void }) {
  const [result, setResult] = useState<RetainedGoalAttachment[] | { error: string }>();
  const [removing, setRemoving] = useState<RetainedGoalAttachment>();
  const { busy, error, run } = useWork();
  const alert = error && <p role="alert">{error}</p>;

  useEffect(() => {
    let current = true;
    async function load() {
      try {
        const files = await call("retainedGoalAttachments");
        if (current) setResult(files);
      } catch (failure) {
        if (current) setResult({ error: explain(failure) });
      }
    }
    void load();
    return () => {
      current = false;
    };
  }, []);

  if (!Array.isArray(result))
    return (
      <Step back={back}>
        {result ? <p role="alert">{result.error}</p> : <p role="status">Looking for files…</p>}
      </Step>
    );

  if (removing)
    return (
      <Step back={() => setRemoving(undefined)}>
        <p>
          This removes the retained copy of <strong dir="auto">{removing.fileName}</strong> from
          this account. Download a copy first if you still need the file.
        </p>
        {alert}
        {busy && <p role="status">Removing the retained copy…</p>}
        <button
          type="button"
          className="primary"
          disabled={busy}
          onClick={() =>
            run(async () => {
              await call("removeRetainedGoalAttachment", removing);
              setResult(result.filter((file) => file.id !== removing.id));
              setRemoving(undefined);
            })
          }
        >
          Remove Retained Copy
        </button>
      </Step>
    );

  return (
    <Step back={back}>
      {result.length ? (
        <>
          <p>Downloaded copies are readable without encryption.</p>
          <ul className="people-list" aria-label="Files From Deleted Goals">
            {result.map((file) => (
              <li key={file.id}>
                <span dir="auto">{file.fileName}</span>
                <button
                  type="button"
                  className="control"
                  aria-label={`Download a Copy of ${file.fileName}`}
                  disabled={busy}
                  onClick={() => run(() => saveRetainedGoalAttachment(file.id))}
                >
                  Download a Copy
                </button>
                <button
                  type="button"
                  className="control"
                  aria-label={`Remove Retained Copy of ${file.fileName}`}
                  disabled={busy}
                  onClick={() => setRemoving(file)}
                >
                  Remove Retained Copy
                </button>
              </li>
            ))}
          </ul>
        </>
      ) : (
        <p>No files from deleted goals are available.</p>
      )}
      {busy && <p role="status">Preparing your download…</p>}
      {alert}
    </Step>
  );
}

function Step({ back, children }: { back: () => void; children: ReactNode }) {
  return (
    <>
      {children}
      <button type="button" className="text-button" onClick={back}>
        Back
      </button>
    </>
  );
}

function WayRow({
  slot,
  removable,
  busy,
  renew,
  remove,
}: {
  slot: Slot;
  removable: boolean;
  busy: boolean;
  renew: () => void;
  remove: () => void;
}) {
  const name = slot.label || wayNames[slot.kind];
  return (
    <li>
      <span>
        <strong dir="auto">{name}</strong>
        {slot.label && <small>{wayNames[slot.kind]}</small>}
        {slot.stale && <small>Your password changed. Add the new one.</small>}
      </span>
      {slot.stale && (
        <button type="button" className="control" disabled={busy} onClick={renew}>
          Update
        </button>
      )}
      {removable && (
        <button
          type="button"
          className="icon-button"
          aria-label={`Remove ${name}`}
          title="Remove"
          disabled={busy}
          onClick={remove}
        >
          <Trash2 size={16} aria-hidden />
        </button>
      )}
    </li>
  );
}

function AddWay({
  account,
  vault,
  kind,
  added,
}: {
  account: Account;
  vault: Vault;
  kind: Adding;
  added: () => void;
}) {
  const { busy, error, run } = useWork();
  return (
    <form
      className="dialog-section"
      onSubmit={(event: SubmitEvent<HTMLFormElement>) => {
        event.preventDefault();
        const fields = new FormData(event.currentTarget);
        const label = String(fields.get("label") ?? "").trim();
        run(async () => {
          const way =
            kind === "security_key"
              ? await createSecurityKey(account, vault, label)
              : await typedWay(account, kind, String(fields.get("secret")));
          // An account has one password, so a new one takes the place of the old one.
          const replaced =
            kind === "password" ? vault.slots.find((slot) => slot.kind === kind)?.id : undefined;
          await call("addWay", { ...way, label }, replaced);
          added();
        });
      }}
    >
      {kind !== "password" && (
        <label>
          Name
          <input
            name="label"
            maxLength={64}
            autoComplete="off"
            placeholder={wayNames[kind]}
            required={kind === "security_key"}
          />
        </label>
      )}
      {kind === "security_key" ? (
        <p className="hint">Your browser asks for the key two or three times.</p>
      ) : (
        <WayField kind={kind} isNew />
      )}
      {error && <p role="alert">{error}</p>}
      <button type="submit" className="primary" disabled={busy}>
        {busy ? "Please Wait…" : `Add ${kind === "password" ? "Password" : wayNames[kind]}`}
      </button>
    </form>
  );
}
