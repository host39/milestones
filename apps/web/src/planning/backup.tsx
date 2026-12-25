import type { BackupDto, BackupPreviewDto, ExportRequest, ProjectDto } from "@milestones/contracts";
import {
  type Archive,
  BackupError,
  downloadBackup,
  prepareBackup,
  resumeBackup,
  uploadBackup,
} from "@web/api/backups";
import { isEncrypted } from "@web/api/browser";
import { ApiError } from "@web/api/errors";
import { readBackup, writeBackup } from "@web/encryption/backups";
import { Download, Password, Preview, Selection } from "@web/planning/backup-controls";
import { type PlanningConnection, unauthorized } from "@web/planning/data";
import { Modal } from "@web/workspace/controls";
import { useCallback, useLayoutEffect, useRef, useState } from "react";

export type BackupAccess = {
  projects: ProjectDto[];
  connection: PlanningConnection;
  getConnection: () => PlanningConnection;
  expire: () => void;
  refresh: () => void;
};

type Props = BackupAccess & {
  mode: "export" | "import";
  owner: string;
  username: string;
  close: () => void;
};

type Step =
  | { kind: "export" }
  | { kind: "import" }
  | { kind: "download"; backup: BackupDto }
  | { kind: "write"; choice: ExportRequest }
  | { kind: "merge"; archive: Archive; counts: BackupPreviewDto }
  | { kind: "done"; message: string }
  | { kind: "stopped" };

const progress = {
  export: "Preparing backup…",
  download: "Downloading backup…",
  write: "Writing backup…",
  import: "Checking backup…",
  merge: "Merging backup…",
  replace: "Replacing planning data…",
};
function isRestore(action?: keyof typeof progress) {
  return action === "merge" || action === "replace";
}

const uncertain = "Couldn’t confirm the import. Check your workspace before trying again.";

function failure(error: unknown) {
  if (error instanceof BackupError) return error.message;
  if (error instanceof ApiError) {
    switch (error.code) {
      case "BACKUPS_UNAVAILABLE":
        return "Backup storage is unavailable on this server.";
      case "BACKUP_DECRYPTION_FAILED":
        return "The password is incorrect or the encrypted backup is damaged.";
      case "BACKUP_IN_PROGRESS":
        return "Another backup is running. Try again later.";
      case "BACKUP_REPLACE_CONFLICT":
        return "The workspace or backup changed, or records conflict. Preview the backup again.";
      case "BACKUP_CONFLICT":
        return "This backup overlaps existing records. Nothing was imported.";
      case "UNSUPPORTED_BACKUP_VERSION":
      case "UNSUPPORTED_BACKUP_CONTENT":
        return "This server doesn’t support the backup version or its contents.";
    }
    if (error.status === 413) return "This backup exceeds the server’s size limit.";
    if (error.status === 429) return "Backup processing is busy. Try again later.";
    if (error.status === 400) return "Check the backup file and options, then try again.";
    if (error.status === 422) return "Check the backup contents and available storage.";
  }
  return "Couldn’t complete the backup request. Try again.";
}

export function Backup({
  mode,
  owner,
  username,
  projects,
  connection,
  getConnection,
  close,
  expire,
  refresh,
}: Props) {
  // The server cannot read an encrypted account, so this device does its part.
  const [onDevice] = useState(isEncrypted);
  const [encrypt, setEncrypt] = useState(onDevice);
  const [step, setStep] = useState<Step>({ kind: mode });
  const [error, setError] = useState<string>();
  const [pending, setPending] = useState<keyof typeof progress>();
  const active = useRef<AbortController | null>(null);

  const stop = useCallback((message: string) => {
    active.current?.abort();
    active.current = null;
    setPending(undefined);
    setStep({ kind: "stopped" });
    setError(message);
  }, []);

  useLayoutEffect(() => {
    function interrupted() {
      if (!active.current) return;
      stop(isRestore(pending) ? uncertain : "Backup interrupted. Try again when connected.");
    }
    function visibility() {
      if (!document.hidden) return;
      if (active.current) interrupted();
      else if (["merge", "download", "write"].includes(step.kind))
        stop("Backup closed in the background. Reopen it to continue.");
    }
    if (connection.phase !== "verified") {
      interrupted();
      setStep({ kind: "stopped" });
    }
    document.addEventListener("visibilitychange", visibility);
    window.addEventListener("offline", interrupted);
    return () => {
      document.removeEventListener("visibilitychange", visibility);
      window.removeEventListener("offline", interrupted);
    };
  }, [connection, pending, step.kind, stop]);
  useLayoutEffect(() => () => active.current?.abort(), []);

  function dismiss() {
    if (isRestore(pending)) {
      stop(uncertain);
      refresh();
    } else close();
  }

  function connected() {
    return (
      connection.phase === "verified" &&
      getConnection() === connection &&
      !document.hidden &&
      navigator.onLine
    );
  }

  function failed(reason: unknown, merging: boolean) {
    const response = reason instanceof ApiError ? reason : undefined;
    if (unauthorized(reason) || response?.status === 412) {
      expire();
      return;
    }
    const rejected =
      merging && (reason instanceof BackupError || (response?.code && response.status < 500));
    if (rejected || response?.code === "BACKUPS_UNAVAILABLE") return stop(failure(reason));
    if (merging) {
      stop(uncertain);
      refresh();
      return;
    }
    if (!(reason instanceof DOMException && reason.name === "AbortError"))
      setError(failure(reason));
  }

  async function run(
    action: keyof typeof progress,
    execute: (signal: AbortSignal) => Promise<Step>
  ) {
    if (active.current || !connected()) return;
    const importing = isRestore(action);
    const controller = new AbortController();
    active.current = controller;
    setPending(action);
    setError(undefined);
    const signal = AbortSignal.any([controller.signal, AbortSignal.timeout(360_000)]);
    try {
      const result = await execute(signal);
      signal.throwIfAborted();
      if (!connected()) throw new Error("Connection changed");
      setStep(result);
      if (importing) refresh();
    } catch (reason) {
      if (!controller.signal.aborted) failed(reason, importing);
    } finally {
      if (active.current === controller) {
        controller.abort();
        active.current = null;
        setPending(undefined);
      }
    }
  }

  function transfer(
    signal: AbortSignal,
    action: "preview" | "merge" | "replace",
    archive: Archive,
    counts?: BackupPreviewDto,
    reassign = false
  ) {
    return onDevice
      ? readBackup(action, archive, counts)
      : uploadBackup({ owner, signal }, action, archive, counts, reassign);
  }

  function content() {
    switch (step.kind) {
      case "done":
        return <p role="status">{step.message}</p>;
      case "stopped":
        return !error && <p role="status">Reconnect and reopen Backup.</p>;
      case "export":
        return (
          <Selection
            projects={projects}
            resume={
              onDevice
                ? undefined
                : () =>
                    run("export", async (signal) => ({
                      kind: "download",
                      backup: await resumeBackup({ owner, signal }),
                    }))
            }
            prepare={(selection) =>
              onDevice
                ? setStep({ kind: "write", choice: selection })
                : run("export", async (signal) => ({
                    kind: "download",
                    backup: await prepareBackup({ owner, signal }, selection),
                  }))
            }
          />
        );
      case "write":
        return (
          <Download
            backup={{
              selectedProjects: step.choice.projectIds?.length ?? null,
              includeAttachments: step.choice.includeAttachments ?? true,
            }}
            encrypt={encrypt}
            setEncrypt={setEncrypt}
            save={(password) =>
              run("write", async (signal) => {
                await writeBackup(step.choice, signal, password);
                return { kind: "done", message: "Backup sent to your browser." };
              })
            }
          />
        );
      case "download":
        return (
          <Download
            backup={step.backup}
            encrypt={encrypt}
            setEncrypt={setEncrypt}
            save={(password) =>
              run("download", async (signal) => {
                await downloadBackup({ owner, signal }, step.backup, password);
                return { kind: "done", message: "Backup sent to your browser." };
              })
            }
          />
        );
      case "merge":
        return (
          <Preview
            counts={step.counts}
            destination={`@${username}`}
            allowTransfer={!onDevice}
            restore={(action, reassign) =>
              run(action, async (signal) => {
                await transfer(signal, action, step.archive, step.counts, reassign);
                return {
                  kind: "done",
                  message: action === "replace" ? "Planning data replaced." : "Backup merged.",
                };
              })
            }
          />
        );
      case "import":
        return (
          <Import
            onDevice={onDevice}
            preview={(archive) =>
              run("import", async (signal) => ({
                kind: "merge",
                archive,
                counts: await transfer(signal, "preview", archive),
              }))
            }
          />
        );
    }
  }

  const finished = step.kind === "done" || step.kind === "stopped";
  const waiting = isRestore(pending) || pending === "export";
  return (
    <Modal
      title={mode === "export" ? "Download Backup" : "Import Backup"}
      variant="small-dialog"
      close={dismiss}
    >
      <div className="dialog-form backup">
        {error && <p role="alert">{error}</p>}
        {pending && (
          <p role="status">
            {progress[pending]}
            {pending === "merge" && " Stopping won’t undo a merge."}
            {pending === "replace" && " Stopping won’t undo a replacement."}
          </p>
        )}
        <div className="backup-step" hidden={Boolean(pending)}>
          {content()}
        </div>
        <button type="button" className="control" onClick={dismiss}>
          {waiting ? "Stop Waiting" : finished ? "Done" : "Cancel"}
        </button>
      </div>
    </Modal>
  );
}

function Import({ onDevice, preview }: { onDevice: boolean; preview: (archive: Archive) => void }) {
  const [file, setFile] = useState<File>();
  const [password, setPassword] = useState("");
  const encrypted = file?.name.toLowerCase().endsWith(".age");
  const tooLong = Array.from(password).length > 1024;
  return (
    <>
      <label>
        Backup File (.zip or .zip.age)
        <input
          type="file"
          accept=".zip,.age"
          onChange={(event) => {
            setFile(event.target.files?.[0]);
            setPassword("");
          }}
        />
      </label>
      {encrypted && (
        <>
          {!onDevice && (
            <p>
              The server uses your password to decrypt the file for preview and again for import.
            </p>
          )}
          <Password label="Backup Password" value={password} change={setPassword} />
        </>
      )}
      {tooLong && <p role="alert">Use up to 1024 characters.</p>}
      <button
        type="button"
        className="primary"
        disabled={!file || (encrypted && (tooLong || !password))}
        onClick={() => file && preview({ file, password: encrypted ? password : undefined })}
      >
        Preview Backup
      </button>
    </>
  );
}
