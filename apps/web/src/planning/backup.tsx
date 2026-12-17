import type { BackupDto, BackupPreviewDto, ExportRequest, ProjectDto } from "@milestones/contracts";
import {
  type Archive,
  BackupError,
  downloadBackup,
  prepareBackup,
  uploadBackup,
} from "@web/api/backups";
import { ApiError } from "@web/api/errors";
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
  | { kind: "merge"; archive: Archive; counts: BackupPreviewDto }
  | { kind: "done"; message: string }
  | { kind: "stopped" };

const progress = {
  export: "Preparing backup…",
  download: "Downloading backup…",
  import: "Checking backup…",
  merge: "Merging backup…",
};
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
      stop(pending === "merge" ? uncertain : "Backup interrupted. Try again when connected.");
    }
    function visibility() {
      if (!document.hidden) return;
      if (active.current) interrupted();
      else if (step.kind === "merge" || step.kind === "download")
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
    if (pending === "merge") {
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
    const rejected = merging && response?.code && response.status < 500;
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
      if (action === "merge") refresh();
    } catch (reason) {
      if (!controller.signal.aborted) failed(reason, action === "merge");
    } finally {
      if (active.current === controller) {
        controller.abort();
        active.current = null;
        setPending(undefined);
      }
    }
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
            prepare={(selection) =>
              run("export", async (signal) => ({
                kind: "download",
                backup: await prepareBackup({ owner, signal }, selection),
              }))
            }
          />
        );
      case "download":
        return (
          <Download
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
            username={username}
            merge={() =>
              run("merge", async (signal) => {
                const counts = await uploadBackup({ owner, signal }, "merge", step.archive);
                if (JSON.stringify(counts) !== JSON.stringify(step.counts))
                  throw new Error("Unexpected merge result");
                return { kind: "done", message: "Backup merged." };
              })
            }
          />
        );
      case "import":
        return (
          <Import
            preview={(archive) =>
              run("import", async (signal) => ({
                kind: "merge",
                archive,
                counts: await uploadBackup({ owner, signal }, "preview", archive),
              }))
            }
          />
        );
    }
  }

  const finished = step.kind === "done" || step.kind === "stopped";
  const waiting = pending === "merge" || pending === "export";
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

function Selection({
  projects,
  prepare,
}: {
  projects: ProjectDto[];
  prepare: (selection: ExportRequest) => void;
}) {
  const [selected, setSelected] = useState(false);
  const [ids, setIds] = useState<string[]>([]);
  const available = new Set(projects.map((project) => project.id));
  const checkedIds = ids.filter((id) => available.has(id));
  const [attachments, setAttachments] = useState(true);
  return (
    <>
      <label>
        Scope
        <select
          value={selected ? "selected" : "all"}
          onChange={(event) => setSelected(event.target.value === "selected")}
        >
          <option value="all">Everything</option>
          <option value="selected" disabled={!projects.length}>
            Selected Projects
          </option>
        </select>
      </label>
      {selected && (
        <fieldset>
          <legend>Projects ({checkedIds.length}/100)</legend>
          {projects.map((project) => {
            const checked = checkedIds.includes(project.id);
            return (
              <label key={project.id}>
                <input
                  type="checkbox"
                  checked={checked}
                  disabled={!checked && checkedIds.length === 100}
                  onChange={() =>
                    setIds(
                      checked
                        ? checkedIds.filter((id) => id !== project.id)
                        : [...checkedIds, project.id]
                    )
                  }
                />
                {project.title}
                {project.archived && " (Archived)"}
              </label>
            );
          })}
        </fieldset>
      )}
      <label>
        <input
          type="checkbox"
          checked={attachments}
          onChange={(event) => setAttachments(event.target.checked)}
        />
        Include Attachments
      </label>
      <p>
        When ready, this unencrypted ZIP replaces the previous backup on the server, even for
        selected projects. You can encrypt the download.
      </p>
      <button
        type="button"
        className="primary"
        disabled={selected && !checkedIds.length}
        onClick={() =>
          prepare({ includeAttachments: attachments, ...(selected && { projectIds: checkedIds }) })
        }
      >
        Prepare Backup
      </button>
    </>
  );
}

function Password({
  label,
  value,
  change,
}: {
  label: string;
  value: string;
  change: (value: string) => void;
}) {
  // Allow one UTF-16 unit beyond 1024 Unicode characters so oversized
  // passwords fail visibly even when every character takes two units.
  return (
    <label>
      {label}
      <input
        type="password"
        autoComplete="off"
        maxLength={2049}
        value={value}
        onChange={(event) => change(event.target.value)}
      />
    </label>
  );
}

function Download({ save }: { save: (password?: string) => void }) {
  const [encrypt, setEncrypt] = useState(false);
  const [password, setPassword] = useState("");
  const [confirm, setConfirm] = useState("");
  const tooLong = Array.from(password).length > 1024;
  return (
    <>
      <p role="status">Backup ready.</p>
      <label>
        <input
          type="checkbox"
          checked={encrypt}
          onChange={(event) => {
            setEncrypt(event.target.checked);
            setPassword("");
            setConfirm("");
          }}
        />
        Encrypt Download
      </label>
      {encrypt && (
        <>
          <p>
            The server uses your password to encrypt the download. A lost password makes this backup
            unreadable.
          </p>
          <Password label="Backup Password" value={password} change={setPassword} />
          <Password label="Confirm Password" value={confirm} change={setConfirm} />
          {tooLong && <p role="alert">Use up to 1024 characters.</p>}
          {confirm && confirm !== password && <p role="alert">Passwords don’t match.</p>}
        </>
      )}
      <button
        type="button"
        className="primary"
        disabled={encrypt && (tooLong || !password || password !== confirm)}
        onClick={() => save(encrypt ? password : undefined)}
      >
        Download {encrypt ? "Encrypted ZIP" : "ZIP"}
      </button>
    </>
  );
}

function Import({ preview }: { preview: (archive: Archive) => void }) {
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
          <p>The server uses your password to decrypt the file for preview and again for import.</p>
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

function Preview({
  counts,
  username,
  merge,
}: {
  counts: BackupPreviewDto;
  username: string;
  merge: () => void;
}) {
  return (
    <>
      <h3>Backup Preview</h3>
      <dl className="detail-fields">
        {(["projects", "goals", "tasks", "subtasks", "attachments"] as const).map((key) => (
          <div key={key}>
            <dt>{key[0].toUpperCase() + key.slice(1)}</dt>
            <dd>{counts[key]}</dd>
          </div>
        ))}
      </dl>
      <p>
        Merge into @{username}? Existing records stay unchanged. Any record overlap stops the entire
        import.
      </p>
      <button type="button" className="primary" onClick={merge}>
        Merge Backup
      </button>
    </>
  );
}
