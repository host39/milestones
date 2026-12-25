import { isEncrypted } from "@web/api/browser";
import { ApiError } from "@web/api/errors";
import { savePrevious } from "@web/encryption/backups";
import { call, type KeyCheck, type Problem } from "@web/encryption/client";
import { EarlierCopy } from "@web/encryption/earlier-copy";
import { explain } from "@web/encryption/ways";
import { type SubmitEvent, useCallback, useEffect, useState } from "react";
import { z } from "zod";

const keyDetails = z.object({
  key: z.object({
    account: z.uuid(),
    code: z.string(),
    own: z.string(),
    standing: z.enum(["new", "changed", "accepted", "verified"]),
    contact: z.object({ name: z.string(), saved: z.string().nullable() }),
  }),
});

function keyOf(error: unknown): KeyCheck | undefined {
  if (
    !(error instanceof ApiError) ||
    !["KEY_NEW", "KEY_CHANGED", "KEY_CONFIRM"].includes(error.code ?? "")
  )
    return;
  return keyDetails.safeParse(error.details).data?.key;
}

/** Nothing to say about a key that `KeyPrompt` shows already. */
export function explainKey(error: unknown) {
  return keyOf(error) && "";
}

type Operation = (signal: AbortSignal, confirmedContact?: string) => Promise<unknown>;
type Confirmation = { check: KeyCheck; verified: boolean };

async function confirm({ check, verified }: Confirmation) {
  const { account, code, standing, contact } = check;
  if (standing === "new" || standing === "changed" || (standing === "accepted" && verified))
    await call("acceptKey", account, code, verified);
  return JSON.stringify([account, code, contact]);
}

type Prompt = {
  check: KeyCheck;
  action?: string;
  name: string;
  accept: (verified: boolean) => void;
  cancel: () => void;
};

/** Repeats a change of who can read something after the person accepted the other one's key. */
export function useKeyCheck(change: (operation: Operation) => Promise<boolean>) {
  const [pending, setPending] = useState<Prompt>();
  async function run(
    name: string,
    operation: Operation,
    done?: () => void,
    confirmation?: Confirmation
  ) {
    setPending(undefined);
    const saved = await change(async (signal) => {
      try {
        const answer = confirmation && (await confirm(confirmation));
        if (!signal.aborted) await operation(signal, answer);
      } catch (error) {
        const check = keyOf(error);
        if (check)
          setPending({
            check,
            name,
            accept: (verified) => void run(name, operation, done, { check, verified }),
            cancel: () => setPending(undefined),
          });
        throw error;
      }
    });
    if (saved) done?.();
    return saved;
  }
  return { pending, run };
}

export function KeyPrompt({
  check,
  name,
  action,
  accept,
  cancel,
  busy,
}: Prompt & { busy: boolean }) {
  const saved = check.contact?.saved;
  const differs = Boolean(saved && saved !== check.contact?.name);
  const missing =
    check.contact && !saved && (check.standing === "verified" || check.standing === "accepted");
  function submit(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault();
    accept(new FormData(event.currentTarget).has("verified"));
  }
  return (
    <form className="key-prompt" onSubmit={submit}>
      <strong dir="auto">Check the Key of {name}</strong>
      {check.contact && (
        <>
          {saved && (
            <p>
              Saved as <bdi>{saved}</bdi>
            </p>
          )}
          {check.contact.name !== name && (
            <p>
              Account name <bdi>{check.contact.name}</bdi>
            </p>
          )}
          <p>
            Account ID <bdi>{check.account}</bdi>
          </p>
          {differs && (
            <p role="alert">
              This name differs from the one you saved. Check the code with the person you intended.
            </p>
          )}
          {missing && (
            <p role="alert">
              You accepted this key before, but no name was saved. Check the code with the person
              you intended.
            </p>
          )}
        </>
      )}
      <p>
        {check.standing === "changed"
          ? "This key is new. That happens when somebody replaces their key, and also when somebody else pretends to be them. Compare the codes before you go on."
          : "Compare these codes in person or on a call to check who will have access."}
      </p>
      <dl className="key-codes">
        <div>
          <dt>Their Code</dt>
          <dd>{check.code}</dd>
        </div>
        <div>
          <dt>Your Code</dt>
          <dd>{check.own}</dd>
        </div>
      </dl>
      <label className="check-row">
        <input
          type="checkbox"
          name="verified"
          required={check.standing === "changed" || differs || missing}
        />
        We Compared the Codes
      </label>
      <div className="key-actions">
        <button type="submit" className="primary" disabled={busy}>
          {action ?? (check.contact ? "Confirm and Continue" : "Accept Key")}
        </button>
        <button type="button" className="control" disabled={busy} onClick={cancel}>
          Not Now
        </button>
      </div>
    </form>
  );
}

function describe({ account, code, count, name, target, title }: Problem) {
  const place = target ? `a shared ${target.kind}` : "your data";
  const named = title ? `“${title}”` : place;
  switch (code) {
    case "UNREADABLE":
      return `${count === 1 ? "1 record" : `${count} records`} in ${place} can’t be opened with your key`;
    case "CLOSED":
      return `The key of ${place} from ${name} can’t be trusted, so it stays closed`;
    case "SHARE_UNAVAILABLE":
      return `Couldn’t load ${place} from ${name} (${target?.id}). Refresh to try again`;
    case "CONTACT_UNAVAILABLE":
      return `Couldn’t check the key for ${name}. Sharing updates for ${named} are paused. Refresh to try again`;
    case "KEY_MISSING":
      return `${name} can’t open ${place} until they turn on encryption`;
    case "KEY_NEW":
      return `Sharing with ${name} waits until you check their key`;
    case "KEY_CHANGED":
      return `The key of ${name} changed. Check it to go on sharing with them`;
    case "MEMBER_LEFT":
      return `${name} gave up the key of ${place}. They get it again after they open Milestones, or you can remove them there`;
    case "MEMBER_NEW":
      return `Check whether ${name} should have direct access to ${named}. If they shouldn’t, remove them there`;
    case "TASKS_RECOVERED":
      return `An interrupted deletion left ${count === 1 ? "one task" : `${count} tasks`}. Find them in the private archived project “Recovered tasks”`;
    case "TASKS_ORPHANED":
      return `${count === 1 ? "One task has" : `${count} tasks have`} no readable project. They’re still encrypted. Recover them before making a full backup or turning encryption off`;
    case "ASSIGNMENTS_PENDING":
      return `Couldn’t remove former members from ${count === 1 ? "1 task" : `${count} tasks`} in ${named}. Assignments do not grant access`;
    case "WENT_BACK":
      return account
        ? "The server’s history changed, as after a backup restore. Check your tasks, files and sharing before clearing this device’s saved records. Some changes may need manual recovery"
        : "The server returned older data or a removal this device couldn’t verify. Check for missing work before making further changes";
    case "FILE_MISSING":
      return `“${title}” is missing from the restored records. This device kept the attachment details. If you still need the file, attach the original again. Remove the missing attachment if it’s still listed`;
    case "UNFINISHED":
      if (name && target)
        return `The sharing key for ${named} hasn’t been updated. ${name} has an invalid key. Check People to remove them or refresh to try again`;
      return "A sharing change isn’t finished. Refresh, then check who still has access";
  }
}

/** What the engine of an unlocked account knows of other people's keys. */
export type KeyAccess = {
  problems: () => Promise<Problem[]>;
  keyOf: (account: string) => Promise<KeyCheck | null | undefined>;
  /** Lets the person into `target` if there is one. */
  accept: (key: KeyCheck, verified: boolean, target?: string) => Promise<void>;
  explain: (error: unknown) => string;
};

const browserKeys: KeyAccess = {
  problems: async () => (isEncrypted() ? call("problems") : []),
  keyOf: async (account) => call("keyOf", account),
  async accept({ account, code }, verified, target) {
    if (target) await call("admit", target, account, code, verified);
    else await call("acceptKey", account, code, verified);
  },
  explain,
};

/** What needs the person's attention in an encrypted account. */
export function EncryptionNotices({
  keys = browserKeys,
  refreshed,
  changed,
}: {
  keys?: KeyAccess;
  refreshed: unknown;
  changed: () => void;
}) {
  const [problems, setProblems] = useState<Problem[]>([]);
  const [open, setOpen] = useState<{ check: KeyCheck; name: string; target?: string }>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const read = useCallback(async () => {
    const found = await keys.problems().catch(() => []);
    // One person can wait in several places.
    setProblems([...new Map(found.map((problem) => [describe(problem), problem])).values()]);
  }, [keys]);
  // biome-ignore lint/correctness/useExhaustiveDependencies: a refresh asks again
  useEffect(() => void read(), [read, refreshed]);

  async function attempt(work: () => Promise<void>) {
    setBusy(true);
    setError("");
    try {
      await work();
    } catch (failure) {
      setError(keys.explain(failure));
    } finally {
      setBusy(false);
    }
  }
  function show(account: string, name: string, target?: string) {
    void attempt(async () => {
      const check = await keys.keyOf(account);
      if (check) setOpen({ check, name, target });
    });
  }

  if (!problems.length) return null;
  return (
    <section className="encryption-notices" aria-label="Encryption">
      <ul>
        {problems.map((problem) => {
          const { account, code, name, target } = problem;
          const isNew = code === "MEMBER_NEW";
          return (
            <li key={describe(problem)}>
              <p>{describe(problem)}</p>
              {code === "WENT_BACK" && account && keys === browserKeys && (
                <EarlierCopy
                  key={account}
                  busy={busy}
                  attempt={attempt}
                  save={savePrevious}
                  accept={async (receipt) => {
                    await call("acceptServerCopy", receipt);
                    await read();
                    changed();
                  }}
                />
              )}
              {account && name && (isNew || code === "KEY_NEW" || code === "KEY_CHANGED") && (
                <button
                  type="button"
                  className="control"
                  disabled={busy}
                  onClick={() => show(account, name, isNew ? target?.id : undefined)}
                >
                  {isNew ? "Let Them In" : "Check Key"}
                </button>
              )}
            </li>
          );
        })}
      </ul>
      {error && <p role="alert">{error}</p>}
      {open && (
        <KeyPrompt
          {...open}
          action={open.target && "Let Them In"}
          busy={busy}
          cancel={() => setOpen(undefined)}
          accept={(verified) =>
            void attempt(async () => {
              const { check, target } = open;
              await keys.accept(check, verified, target);
              setOpen(undefined);
              await read();
              changed();
            })
          }
        />
      )}
    </section>
  );
}
