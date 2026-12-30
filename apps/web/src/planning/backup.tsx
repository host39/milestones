import type { BackupPreviewDto, ExportRequest, ProjectDto } from "@milestones/contracts";
import { type Archive, BackupError } from "@web/api/backups";
import { readBackup, writeBackup } from "@web/encryption/backups";
import { EncryptionError } from "@web/encryption/client";
import {
  BackupOmissions,
  Download,
  Password,
  Preview,
  Selection,
} from "@web/planning/backup-controls";
import type { PlanningConnection } from "@web/planning/data";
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
  username: string;
  close: () => void;
};

type Step =
  | { kind: "export" }
  | { kind: "import" }
  | { kind: "write"; choice: ExportRequest }
  | { kind: "merge"; archive: Archive; counts: BackupPreviewDto }
  | { kind: "done"; message: string; omissions?: string[] }
  | { kind: "stopped" };

const progress = {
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
  return error instanceof BackupError
    ? error.message
    : "Couldn’t complete the backup request. Try again.";
}

export function Backup({
  mode,
  username,
  projects,
  connection,
  getConnection,
  close,
  expire,
  refresh,
}: Props) {
  const [encrypt, setEncrypt] = useState(true);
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
      else if (["merge", "write"].includes(step.kind))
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
    if (
      reason instanceof EncryptionError &&
      ["ACCOUNT_CHANGED", "UNAUTHORIZED"].includes(reason.code)
    ) {
      expire();
      return;
    }
    if (merging) {
      if (reason instanceof BackupError) stop(reason.message);
      else {
        stop(uncertain);
        refresh();
      }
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

  function content() {
    switch (step.kind) {
      case "done":
        return (
          <>
            <p role="status">{step.message}</p>
            {step.omissions && <BackupOmissions omissions={step.omissions} />}
          </>
        );
      case "stopped":
        return !error && <p role="status">Reconnect and reopen Backup.</p>;
      case "export":
        return (
          <Selection projects={projects} prepare={(choice) => setStep({ kind: "write", choice })} />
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
                const omissions = await writeBackup(step.choice, signal, password);
                return {
                  kind: "done",
                  message: "Backup sent to your browser.",
                  omissions: omissions ?? undefined,
                };
              })
            }
          />
        );
      case "merge":
        return (
          <Preview
            counts={step.counts}
            destination={`@${username}`}
            restore={(action, reassign) =>
              run(action, async () => {
                await readBackup(action, step.archive, step.counts, reassign);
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
            preview={(archive) =>
              run("import", async () => ({
                kind: "merge",
                archive,
                counts: await readBackup("preview", archive),
              }))
            }
          />
        );
    }
  }

  const finished = step.kind === "done" || step.kind === "stopped";
  const waiting = isRestore(pending);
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
      {encrypted && <Password label="Backup Password" value={password} change={setPassword} />}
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
