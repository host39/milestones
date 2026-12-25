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
  }),
});

function keyOf(error: unknown): KeyCheck | undefined {
  if (!(error instanceof ApiError) || !["KEY_NEW", "KEY_CHANGED"].includes(error.code ?? ""))
    return;
  return keyDetails.safeParse(error.details).data?.key;
}

/** Nothing to say about a key that `KeyPrompt` shows already. */
export function explainKey(error: unknown) {
  return keyOf(error) && "";
}

type Operation = (signal: AbortSignal) => Promise<unknown>;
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
  async function run(name: string, operation: Operation, done?: () => void) {
    setPending(undefined);
    const saved = await change(async (signal) => {
      try {
        await operation(signal);
      } catch (error) {
        const check = keyOf(error);
        if (check)
          setPending({
            check,
            name,
            accept: (verified) =>
              void run(
                name,
                async (signal) => {
                  await call("acceptKey", check.account, check.code, verified);
                  await operation(signal);
                },
                done
              ),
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
  function submit(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault();
    accept(new FormData(event.currentTarget).has("verified"));
  }
  return (
    <form className="key-prompt" onSubmit={submit}>
      <strong dir="auto">Check the Key of {name}</strong>
      <p>
        {check.standing === "changed"
          ? "This key is new. That happens when somebody replaces their key, and also when somebody else pretends to be them. Compare the codes before you go on."
          : "Compare the codes in person or on a call. If they match, only the two of you can read what you share."}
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
        <input type="checkbox" name="verified" required={check.standing === "changed"} />
        We Compared the Codes
      </label>
      <div className="key-actions">
        <button type="submit" className="primary" disabled={busy}>
          {action ?? "Accept Key"}
        </button>
        <button type="button" className="control" disabled={busy} onClick={cancel}>
          Not Now
        </button>
      </div>
    </form>
  );
}

function describe({ code, count, name, target, title }: Problem) {
  const place = target ? `a shared ${target.kind}` : "your data";
  switch (code) {
    case "UNREADABLE":
      return `${count === 1 ? "1 record" : `${count} records`} in ${place} can’t be opened with your key`;
    case "CLOSED":
      return `The key of ${place} from ${name} can’t be trusted, so it stays closed`;
    case "KEY_MISSING":
      return `${name} can’t open ${place} until they turn on encryption`;
    case "KEY_NEW":
      return `Sharing with ${name} waits until you check their key`;
    case "KEY_CHANGED":
      return `The key of ${name} changed. Check it to go on sharing with them`;
    case "MEMBER_NEW":
      return `The server says that ${name} may open ${title ? `“${title}”` : place}, but no device of yours let them in. If you didn’t either, remove them there`;
    case "TASKS_RECOVERED":
      return `An interrupted deletion left ${count === 1 ? "one task" : `${count} tasks`}. Find them in the private archived project “Recovered tasks”`;
    case "TASKS_ORPHANED":
      return `${count === 1 ? "One task has" : `${count} tasks have`} no readable project. They’re still encrypted. Recover them before making a full backup or turning encryption off`;
    case "WENT_BACK":
      return "The server’s history changed, as after a backup restore. Check your tasks, files and sharing before clearing this device’s saved records. Some changes may need manual recovery";
    case "FILE_MISSING":
      return `“${title}” is missing from the restored records. This device kept the attachment details. If you still need the file, attach the original again. Remove the missing attachment if it’s still listed`;
    case "UNFINISHED":
      return "A change to who can read something isn’t finished yet. Refresh to try again";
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
