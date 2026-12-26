import type { EncryptionDto } from "@milestones/contracts";
import { SessionList } from "@web/auth/sessions";
import {
  type Account,
  call,
  continueTurningOn,
  isUnlocked,
  type RetainedGoalAttachment,
  readStatus,
  readVault,
  replaceKey,
  type Slot,
  saveRetainedGoalAttachment,
  turnOff,
  turnOn,
  type Vault,
  type Way,
} from "@web/encryption/client";
import { UnlockForm } from "@web/encryption/gate";
import { createSecurityKey, hasSecurityKeys } from "@web/encryption/security-key";
import { explain, typedWay, WayField, wayNames } from "@web/encryption/ways";
import { purgeHome } from "@web/planning/home-cache";
import { SectionStatus } from "@web/planning/task-section";
import { Modal } from "@web/workspace/controls";
import { Copy, Trash2 } from "lucide-react";
import { type ReactNode, type SubmitEvent, useCallback, useEffect, useState } from "react";

type Overview = EncryptionDto & { vault?: Vault; staying: boolean };
type Props = {
  account: Account;
  expire: () => void;
  close: () => void;
};
type Work = (work: () => Promise<void>) => void;

async function readOverview(account: string): Promise<Overview> {
  const status = await readStatus(account);
  const on = isUnlocked(account);
  const vault = on ? await call("vault") : status.available ? await readVault() : undefined;
  return { ...status, vault, staying: on && (await call("isStaying")) };
}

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
  const [data, setData] = useState<Overview | "failed">();
  const load = useCallback(
    () => readOverview(account.id).then(setData, () => setData("failed")),
    [account.id]
  );
  useEffect(() => void load(), [load]);

  function content() {
    if (!data || data === "failed")
      return <SectionStatus data={data} name="encryption" retry={() => void load()} />;
    if (isUnlocked(account.id) && data.vault)
      return (
        <Manage
          account={account}
          vault={data.vault}
          staying={data.staying}
          reload={load}
          expire={expire}
        />
      );
    if (!data.available) return <p>This server doesn’t offer encryption. Ask its administrator.</p>;
    if (data.vault) return <Continue account={account} vault={data.vault} />;
    return <TurnOn account={account} reload={() => void load()} />;
  }
  return (
    <Modal title="Encryption" variant="small-dialog" close={close}>
      <div className="dialog-form">{content()}</div>
    </Modal>
  );
}

function TurnOn({ account, reload }: { account: Account; reload: () => void }) {
  const [accepted, setAccepted] = useState(false);
  if (accepted)
    return (
      <NewKey
        account={account}
        action="Turn On Encryption"
        working="Encrypting your data… Keep this page open."
        save={async (ways) => {
          try {
            await purgeHome();
            await turnOn(account, ways);
          } catch (failure) {
            // The vault may exist by now, and then this continues from there.
            if (await readVault().catch(() => undefined)) reload();
            throw failure;
          }
        }}
      />
    );
  return (
    <>
      <p>
        Your device encrypts everything you write before it leaves, so the server and its backups
        can’t read it. It still sees how many items you have and when they change, and your name and
        username.
      </p>
      <p>
        <strong>If you lose every way to unlock, your data is gone.</strong> Nobody can recover it,
        not even the server’s administrator.
      </p>
      <p>While encryption is on, these don’t work:</p>
      <ul className="bullet-list">
        <li>Backups on the server. This device can write them</li>
        <li>Connected AI apps</li>
        <li>The link with Taskies on the server</li>
        <li>Sharing with people who don’t use encryption</li>
      </ul>
      <p>
        When you ask the assistant, your AI provider and this server see the question and the
        summary that you send with it.
      </p>
      <button type="button" className="primary" onClick={() => setAccepted(true)}>
        Continue
      </button>
    </>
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

/** Turning encryption on or off was interrupted between the vault and the data. */
function Continue({ account, vault }: { account: Account; vault: Vault }) {
  const [unlocked, setUnlocked] = useState(false);
  const { busy, error, run } = useWork();
  if (!unlocked)
    return (
      <>
        <p>
          Encryption was interrupted, and your data isn’t encrypted. Unlock the key to continue or
          to remove it.
        </p>
        <UnlockForm account={account} vault={vault} opened={() => setUnlocked(true)} />
      </>
    );
  return (
    <>
      <p>Your data isn’t encrypted yet.</p>
      {error && <p role="alert">{error}</p>}
      {busy && <p role="status">Please wait… Keep this page open.</p>}
      <button
        type="button"
        className="primary"
        disabled={busy}
        onClick={() =>
          run(async () => {
            await purgeHome();
            await continueTurningOn(account);
          })
        }
      >
        Finish Turning On
      </button>
      <button
        type="button"
        className="control"
        disabled={busy}
        onClick={() => run(() => turnOff(account))}
      >
        Leave Encryption Off
      </button>
    </>
  );
}

type Adding = "password" | "passphrase" | "security_key";

function Manage({
  account,
  vault,
  staying,
  reload,
  expire,
}: {
  account: Account;
  vault: Vault;
  staying: boolean;
  reload: () => Promise<void>;
  expire: () => void;
}) {
  const [step, setStep] = useState<"replace" | "sessions" | "off" | "retained" | Adding>();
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
            await replaceKey(account, ways);
            back();
            await reload();
          }}
        />
      </Step>
    );
  if (step === "off")
    return (
      <Step back={back}>
        <p>
          The server stores your data unencrypted again, and everyone who runs it can read it. Stop
          sharing and leave everything others share with you first.
        </p>
        {alert}
        {busy && <p role="status">Decrypting your data… Keep this page open.</p>}
        <button
          type="button"
          className="primary"
          disabled={busy}
          onClick={() => run(() => turnOff(account))}
        >
          Turn Off Encryption
        </button>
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

  const kinds = vault.slots.map(({ kind }) => kind);
  return (
    <>
      <p>Your data is encrypted. These unlock it.</p>
      <ul className="people-list" aria-label="Ways to Unlock">
        {vault.slots.map((slot) => (
          <WayRow
            key={slot.id}
            slot={slot}
            removable={
              vault.slots.length > 2 &&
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
      {alert}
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
      <label className="check-row">
        <input
          type="checkbox"
          checked={staying}
          disabled={busy}
          onChange={({ currentTarget: { checked } }) =>
            run(async () => {
              await call("stay", checked);
              await reload();
            })
          }
        />
        Stay Unlocked in This Browser
      </label>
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
        <button type="button" className="control" onClick={() => setStep("off")}>
          Turn Off
        </button>
      </div>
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
