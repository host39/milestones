import type { BackupDto, BackupPreviewDto, ExportRequest } from "@milestones/contracts";
import { type ReactNode, useState } from "react";

export function Selection({
  projects,
  filter,
  prepare,
  resume,
}: {
  projects: { id: string; title: string; archived?: boolean }[];
  /** Set when `projects` is only the filtered part of the list, so ticks outside it stay. */
  filter?: ReactNode;
  prepare: (selection: ExportRequest) => void;
  /** Opens the last backup on the server. Without it, this device writes the backup. */
  resume?: () => void;
}) {
  const [selected, setSelected] = useState(false);
  const [ids, setIds] = useState<string[]>([]);
  const available = new Set(projects.map((project) => project.id));
  const checkedIds = filter ? ids : ids.filter((id) => available.has(id));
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
          <option value="selected" disabled={!projects.length && !filter}>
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
      {selected && filter}
      <label>
        <input
          type="checkbox"
          checked={attachments}
          onChange={(event) => setAttachments(event.target.checked)}
        />
        Include Attachments
      </label>
      <p>
        {resume
          ? "When ready, this unencrypted ZIP replaces the previous backup on the server, even for selected projects. You can encrypt the download."
          : "This device writes the backup. The server gets nothing of it. Comments and status updates are not in a backup."}
      </p>
      <button
        type="button"
        className="primary"
        disabled={selected && !checkedIds.length}
        onClick={() =>
          prepare({ includeAttachments: attachments, ...(selected && { projectIds: checkedIds }) })
        }
      >
        {resume ? "Prepare Backup" : "Next"}
      </button>
      {resume && (
        <button type="button" className="control" onClick={resume}>
          Open Existing Backup
        </button>
      )}
    </>
  );
}

export function Password({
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

export type Encryption = { encrypt: boolean; setEncrypt: (value: boolean) => void };
const exportTime = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

export function Download({
  backup,
  save,
  encrypt,
  setEncrypt,
}: Encryption & {
  /** This device writes a backup without `requestedAt` when it is saved. */
  backup: Pick<BackupDto, "selectedProjects" | "includeAttachments"> & { requestedAt?: string };
  save: (password?: string) => void;
}) {
  const [password, setPassword] = useState("");
  const [confirm, setConfirm] = useState("");
  const { requestedAt } = backup;
  const tooLong = Array.from(password).length > 1024;
  return (
    <>
      {requestedAt && <p role="status">Backup ready.</p>}
      <dl className="detail-fields">
        {requestedAt && (
          <div>
            <dt>Export Requested</dt>
            <dd>
              <time dateTime={requestedAt}>{exportTime.format(new Date(requestedAt))}</time>
            </dd>
          </div>
        )}
        <div>
          <dt>Scope</dt>
          <dd>
            {backup.selectedProjects === null
              ? "Full Account"
              : `Selected Projects (${backup.selectedProjects})`}
          </dd>
        </div>
        <div>
          <dt>Attachments</dt>
          <dd>{backup.includeAttachments ? "Included" : "Excluded"}</dd>
        </div>
      </dl>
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
            {requestedAt && "The server uses your password to encrypt the download. "}A lost
            password makes this backup unreadable.
          </p>
          <Password label="Backup Password" value={password} change={setPassword} />
          <Password label="Confirm Password" value={confirm} change={setConfirm} />
          {tooLong && <p role="alert">Use up to 1024 characters.</p>}
          {confirm && confirm !== password && <p role="alert">Passwords don’t match.</p>}
        </>
      )}
      {!encrypt && !requestedAt && (
        <p role="alert">Anyone who gets this file can read everything in it.</p>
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

export function Preview({
  counts,
  destination,
  allowTransfer = false,
  restore,
}: {
  counts: BackupPreviewDto;
  destination: string;
  allowTransfer?: boolean;
  restore: (action: "merge" | "replace", reassign?: boolean) => void;
}) {
  const [replace, setReplace] = useState(false);
  const [reassign, setReassign] = useState(false);
  const [confirmation, setConfirmation] = useState("");
  return (
    <>
      <h3>Backup Preview</h3>
      {counts.omissions && (
        <div role="alert">
          This backup is incomplete. You can merge the readable records.
          <ul>
            {counts.omissions.map((entry) => (
              <li key={entry}>{entry}</li>
            ))}
          </ul>
        </div>
      )}
      <dl className="detail-fields">
        {(["projects", "goals", "tasks", "subtasks", "attachments"] as const).map((key) => (
          <div key={key}>
            <dt>{key[0].toUpperCase() + key.slice(1)}</dt>
            <dd>{counts[key]}</dd>
          </div>
        ))}
      </dl>
      {counts.replacementToken && !counts.omissions ? (
        <label>
          <input
            type="checkbox"
            checked={replace}
            onChange={(event) => {
              setReplace(event.target.checked);
              setReassign(false);
              setConfirmation("");
            }}
          />
          Replace All Planning Data
        </label>
      ) : (
        <p>Replacement requires a full account backup with attachments.</p>
      )}
      {replace && counts.replacementToken && !counts.omissions ? (
        <>
          <p role="alert">
            This permanently replaces all goals, projects, tasks, history and attachments for{" "}
            {destination}. You’ll lose comments, status updates, assignees, notifications and
            progress samples for these items. Shared access and invitations end. You’ll need to
            invite people again. Your account and credentials stay unchanged.
          </p>
          <label>
            Type REPLACE to confirm
            <input
              autoComplete="off"
              value={confirmation}
              onChange={(event) => setConfirmation(event.target.value)}
            />
          </label>
          <button
            type="button"
            className="primary"
            disabled={confirmation !== "REPLACE"}
            onClick={() => restore("replace")}
          >
            Replace Planning Data
          </button>
        </>
      ) : (
        <>
          {allowTransfer && (
            <label>
              <input
                type="checkbox"
                checked={reassign}
                onChange={(event) => setReassign(event.target.checked)}
              />
              Use new IDs only where another account already uses them
            </label>
          )}
          {reassign ? (
            <p>
              Merge into {destination}? Imported projects will be excluded from assistants. External
              Taskies IDs stay unchanged. Overlap with your own IDs still stops the import.
              Repeating this transfer can create duplicates.
            </p>
          ) : (
            <p>
              Merge into {destination}? Existing records stay unchanged. Any record overlap stops
              the entire import.
            </p>
          )}
          <button type="button" className="primary" onClick={() => restore("merge", reassign)}>
            {reassign ? "Confirm Transfer" : "Merge Backup"}
          </button>
        </>
      )}
    </>
  );
}
