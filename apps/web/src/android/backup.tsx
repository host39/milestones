import type { BackupDto, ExportRequest } from "@milestones/contracts";
import {
  type Account,
  code,
  discardBackup,
  needsSession,
  pageSize,
  prepareBackup,
  previewBackup,
  type Receipt,
  read,
  restoreBackup,
  resumeBackup,
  saveBackup,
} from "@web/android/api";
import { BackupError } from "@web/api/backups";
import {
  Download,
  type Encryption,
  Password,
  Preview,
  Selection,
} from "@web/planning/backup-controls";
import { Modal } from "@web/workspace/controls";
import { useEffect, useLayoutEffect, useRef, useState } from "react";

type Props = {
  account: Account;
  mode: "export" | "import";
  checking: boolean;
  online: boolean;
  recheck: () => void;
  refresh: () => void;
  close: () => void;
};

type Step =
  | { kind: "export" | "import" }
  | { kind: "save"; backup: BackupDto }
  | { kind: "merge"; receipt: Receipt; password?: string }
  | { kind: "done"; message: string }
  | { kind: "stopped" };

const progress = {
  export: "Preparing backup…",
  save: "Saving backup…",
  import: "Checking backup…",
  merge: "Merging backup… Closing this window won’t undo a merge.",
  replace: "Replacing planning data… Closing this window won’t undo a replacement.",
};
const uncertain = "Couldn’t confirm the import. Check your workspace before trying again.";

function failure(reason: unknown, action: keyof typeof progress) {
  const merging = action === "merge" || action === "replace";
  if (reason instanceof BackupError) return reason.message;
  switch (code(reason)) {
    case "INVALID_BACKUP":
      return "Check the backup file and password. The backup may be damaged.";
    case "CONFLICT":
      if (action === "replace")
        return "The workspace or backup changed, or records conflict. Preview the backup again.";
      return merging
        ? "This backup overlaps existing records. Nothing was imported."
        : "Another backup is running. Try again later.";
    case "EXPIRED":
      return "The preview expired. Open the backup again.";
    case "RATE":
    case "BUSY":
      return "Backup processing is busy. Try again later.";
    default:
      if (action === "save")
        return "Couldn’t confirm the download. The file may be incomplete. Try saving to a new file.";
      return merging
        ? uncertain
        : "Couldn’t complete the backup request. Check your file and connection.";
  }
}

export function Backup({ account, mode, checking, online, recheck, refresh, close }: Props) {
  const [encrypt, setEncrypt] = useState(false);
  const [step, setStep] = useState<Step>({ kind: mode });
  const [error, setError] = useState<string>();
  const [pending, setPending] = useState<keyof typeof progress>();
  const active = useRef<AbortController | null>(null);
  const handle = useRef<string | undefined>(undefined);
  const { origin, owner } = account;

  useLayoutEffect(() => {
    function discard(id: string) {
      void discardBackup({ origin, owner }, id).catch((reason) => {
        if (needsSession(reason)) recheck();
      });
    }
    return () => {
      active.current?.abort();
      if (handle.current) discard(handle.current);
    };
  }, [origin, owner, recheck]);

  async function accept(result: Step, signal: AbortSignal) {
    if (result.kind === "merge") {
      if (signal.aborted) return discardBackup(account, result.receipt.handle);
      handle.current = result.receipt.handle;
    }
    if (!signal.aborted) setStep(result);
  }

  function failed(reason: unknown, action: keyof typeof progress, signal: AbortSignal) {
    if (needsSession(reason)) return recheck();
    if (signal.aborted || code(reason) === "CANCELLED") return;
    if (action === "merge" || action === "replace") setStep({ kind: "stopped" });
    setError(failure(reason, action));
  }

  async function run(
    action: keyof typeof progress,
    execute: (signal: AbortSignal) => Promise<Step>
  ) {
    if (active.current || checking || document.hidden || !navigator.onLine || !online) return;
    const controller = new AbortController();
    active.current = controller;
    setPending(action);
    setError(undefined);
    try {
      await accept(await execute(controller.signal), controller.signal);
    } catch (reason) {
      failed(reason, action, controller.signal);
    } finally {
      if (action === "merge" || action === "replace") refresh();
      active.current = null;
      if (!controller.signal.aborted) setPending(undefined);
    }
  }

  // Opening Android's document picker backgrounds the WebView. Keep the pending
  // request but render nothing until the same account has been verified again.
  if (checking) return null;
  function content() {
    switch (step.kind) {
      case "export":
        return (
          <Projects
            account={account}
            recheck={recheck}
            resume={() =>
              run("export", async (signal) => ({
                kind: "save",
                backup: await resumeBackup(account, signal),
              }))
            }
            prepare={(selection) =>
              run("export", async (signal) => ({
                kind: "save",
                backup: await prepareBackup(account, selection, signal),
              }))
            }
          />
        );
      case "save":
        return (
          <Download
            backup={step.backup}
            encrypt={encrypt}
            setEncrypt={setEncrypt}
            save={(password) =>
              run("save", async () => {
                await saveBackup(account, step.backup, password);
                return { kind: "done", message: "Backup saved." };
              })
            }
          />
        );
      case "import":
        return (
          <Import
            encrypt={encrypt}
            setEncrypt={setEncrypt}
            preview={(password) =>
              run("import", async () => ({
                kind: "merge",
                receipt: await previewBackup(account, password),
                password,
              }))
            }
          />
        );
      case "merge":
        return (
          <Preview
            counts={step.receipt.preview}
            destination={`${account.displayName} on ${origin}`}
            restore={(action) =>
              run(action, async () => {
                await restoreBackup(account, step.receipt, action, step.password);
                handle.current = undefined;
                return {
                  kind: "done",
                  message: action === "replace" ? "Planning data replaced." : "Backup merged.",
                };
              })
            }
          />
        );
      case "done":
        return <p role="status">{step.message}</p>;
      case "stopped":
        return null;
    }
  }
  const finished = step.kind === "done" || step.kind === "stopped";
  return (
    <Modal
      title={mode === "export" ? "Download Backup" : "Import Backup"}
      variant="small-dialog reader-dialog"
      close={close}
    >
      <div className="dialog-form backup">
        {error && <p role="alert">{error}</p>}
        {pending && <p role="status">{progress[pending]}</p>}
        {!online && !pending && !finished && <p role="status">Reconnect to continue.</p>}
        {(online || finished) && (
          <div className="backup-step" hidden={Boolean(pending)}>
            {content()}
          </div>
        )}
        <button type="button" className="control" onClick={close}>
          {pending ? "Stop Waiting" : finished ? "Done" : "Cancel"}
        </button>
      </div>
    </Modal>
  );
}

function Import({
  preview,
  encrypt,
  setEncrypt,
}: Encryption & { preview: (password?: string) => void }) {
  const [password, setPassword] = useState("");
  const tooLong = Array.from(password).length > 1024;
  return (
    <>
      <label>
        <input
          type="checkbox"
          checked={encrypt}
          onChange={(event) => {
            setEncrypt(event.target.checked);
            setPassword("");
          }}
        />
        Encrypted Backup (.zip.age)
      </label>
      {encrypt && (
        <>
          <p>The server uses your password to decrypt the file for preview and again for import.</p>
          <Password label="Backup Password" value={password} change={setPassword} />
          {tooLong && <p role="alert">Use up to 1024 characters.</p>}
        </>
      )}
      <button
        type="button"
        className="primary"
        disabled={encrypt && (!password || tooLong)}
        onClick={() => preview(encrypt ? password : undefined)}
      >
        Choose and Preview Backup
      </button>
    </>
  );
}

function Projects({
  account,
  recheck,
  prepare,
  resume,
}: Pick<Props, "account" | "recheck"> & {
  prepare: (selection: ExportRequest) => void;
  resume: () => void;
}) {
  const [archived, setArchived] = useState(false);
  const [offset, setOffset] = useState(0);
  const [page, setPage] = useState<{ items: { id: string; title: string }[]; total: number }>();
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    let current = true;
    read(account, { offset, archived })
      .then((result) => {
        if (current && result.kind === "projects") setPage(result);
      })
      .catch((error) => {
        if (needsSession(error)) recheck();
        else if (current) setFailed(true);
      });
    return () => {
      current = false;
    };
  }, [account, offset, archived, recheck]);
  function go(next: number) {
    setPage(undefined);
    setOffset(next);
  }
  if (failed)
    return <p role="alert">Couldn’t load projects. Reopen Download Backup to try again.</p>;
  return (
    <>
      {!page && <p role="status">Loading projects…</p>}
      <div hidden={!page} className="backup-step">
        <Selection
          projects={page?.items ?? []}
          prepare={prepare}
          resume={resume}
          pages={
            <>
              <label>
                <input
                  type="checkbox"
                  checked={archived}
                  onChange={(event) => {
                    setArchived(event.target.checked);
                    go(0);
                  }}
                />
                Show Archived Projects
              </label>
              {page && !page.items.length && (
                <p role="status">No {archived ? "archived" : "active"} projects here.</p>
              )}
              {(offset > 0 || (page && page.total > pageSize)) && (
                <div className="form-actions">
                  <button
                    className="control"
                    type="button"
                    disabled={!offset}
                    onClick={() => go(offset - pageSize)}
                  >
                    Previous
                  </button>
                  <button
                    className="control"
                    type="button"
                    disabled={!page || offset + pageSize >= page.total}
                    onClick={() => go(offset + pageSize)}
                  >
                    Next
                  </button>
                </div>
              )}
            </>
          }
        />
      </div>
    </>
  );
}
