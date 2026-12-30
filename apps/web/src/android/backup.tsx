import type { ExportRequest } from "@milestones/contracts";
import {
  type Account,
  code,
  discardBackup,
  needsSession,
  previewBackup,
  type Receipt,
  readProjects,
  restoreBackup,
  saveBackup,
} from "@web/android/api";
import { BackupError } from "@web/api/backups";
import {
  BackupOmissions,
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
  | { kind: "save"; choice: ExportRequest }
  | { kind: "merge"; receipt: Receipt; password?: string }
  | { kind: "done"; message: string; omissions?: string[] }
  | { kind: "stopped" };

const progress = {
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
    case "BACKUP_DECRYPTION_FAILED":
      return "The password is incorrect or the encrypted backup is damaged.";
    case "INVALID_ARCHIVE":
    case "INVALID_BACKUP":
      return action === "save"
        ? "The backup download was invalid or incomplete. Try saving to a new file."
        : "Check the backup file and password. The backup may be damaged.";
    case "BACKUP_ROW_LIMIT":
      return "This backup includes more than 100,000 records. Select fewer projects.";
    case "BACKUP_ATTACHMENT_LIMIT":
      return "This backup includes more than 256 attachments. Export without attachments or select fewer projects.";
    case "BACKUP_FORMAT_LIMIT":
      return "This backup exceeds the archive processing limits. Select fewer projects or export without attachments.";
    case "BACKUP_INCOMPLETE":
      return "Some records or attachments could not be included. No backup data was saved.";
    case "BACKUP_TOO_LARGE":
      return action === "save"
        ? "This backup exceeds the 512 MiB limit. Select fewer projects or export without attachments."
        : "Choose a backup within the 512 MiB limit.";
    case "BACKUP_REPLACE_CONFLICT":
      return "The workspace or backup changed, or records conflict. Preview the backup again.";
    case "BACKUP_CONFLICT":
    case "RECORD_ID_RESERVED":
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
  const [encrypt, setEncrypt] = useState(mode === "export");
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
            prepare={(choice) => setStep({ kind: "save", choice })}
          />
        );
      case "save":
        return (
          <Download
            backup={{
              selectedProjects: step.choice.projectIds?.length ?? null,
              includeAttachments: step.choice.includeAttachments ?? true,
            }}
            encrypt={encrypt}
            setEncrypt={setEncrypt}
            save={(password) =>
              run("save", async () => {
                const { omissions } = await saveBackup(account, step.choice, password);
                return { kind: "done", message: "Backup saved.", omissions };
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
            restore={(action, reassign) =>
              run(action, async () => {
                await restoreBackup(account, step.receipt, action, step.password, reassign);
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
        return (
          <>
            <p role="status">{step.message}</p>
            {step.omissions && <BackupOmissions omissions={step.omissions} />}
          </>
        );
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
}: Pick<Props, "account" | "recheck"> & {
  prepare: (selection: ExportRequest) => void;
}) {
  const [archived, setArchived] = useState(false);
  const [projects, setProjects] = useState<Awaited<ReturnType<typeof readProjects>>>();
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    const request = new AbortController();
    readProjects(account, archived, request.signal)
      .then((rows) => {
        if (!request.signal.aborted) setProjects(rows);
      })
      .catch((error) => {
        if (needsSession(error)) recheck();
        else if (!request.signal.aborted) setFailed(true);
      });
    return () => request.abort();
  }, [account, archived, recheck]);
  if (failed)
    return <p role="alert">Couldn’t load projects. Reopen Download Backup to try again.</p>;
  return (
    <>
      {!projects && <p role="status">Loading projects…</p>}
      <div hidden={!projects} className="backup-step">
        <Selection
          projects={projects ?? []}
          prepare={prepare}
          filter={
            <>
              <label>
                <input
                  type="checkbox"
                  checked={archived}
                  onChange={(event) => {
                    setArchived(event.target.checked);
                    setProjects(undefined);
                  }}
                />
                Show Archived Projects
              </label>
              {projects?.length === 0 && (
                <p role="status">No {archived ? "archived" : "active"} projects here.</p>
              )}
            </>
          }
        />
      </div>
    </>
  );
}
