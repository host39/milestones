import type { BackupPreviewDto } from "@milestones/contracts";
import { useState } from "react";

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

export function Download({
  includeAttachments,
  setIncludeAttachments,
  save,
  encrypt,
  setEncrypt,
}: Encryption & {
  includeAttachments: boolean;
  setIncludeAttachments: (value: boolean) => void;
  save: (password?: string) => void;
}) {
  const [password, setPassword] = useState("");
  const [confirm, setConfirm] = useState("");
  const tooLong = Array.from(password).length > 1024;
  return (
    <>
      <p>The device backs up your account. Comments and status updates are excluded.</p>
      <label>
        <input
          type="checkbox"
          checked={includeAttachments}
          onChange={(event) => setIncludeAttachments(event.target.checked)}
        />
        Include Attachments
      </label>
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
          <p>A lost password makes this backup unreadable.</p>
          <Password label="Backup Password" value={password} change={setPassword} />
          <Password label="Confirm Password" value={confirm} change={setConfirm} />
          {tooLong && <p role="alert">Use up to 1024 characters.</p>}
          {confirm && confirm !== password && <p role="alert">Passwords don’t match.</p>}
        </>
      )}
      {!encrypt && <p role="alert">Anyone who gets this file can read everything in it.</p>}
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

export function BackupOmissions({ omissions }: { omissions: string[] }) {
  return (
    <div role="alert">
      This backup is incomplete. You can merge the readable records.
      <ul>
        {omissions.map((entry) => (
          <li key={entry}>{entry}</li>
        ))}
      </ul>
    </div>
  );
}

export function Preview({
  counts,
  destination,
  restore,
}: {
  counts: BackupPreviewDto;
  destination: string;
  restore: (action: "merge" | "replace", reassign?: boolean) => void;
}) {
  const [replace, setReplace] = useState(false);
  const [reassign, setReassign] = useState(false);
  const [confirmation, setConfirmation] = useState("");
  return (
    <>
      <h3>Backup Preview</h3>
      {counts.omissions && <BackupOmissions omissions={counts.omissions} />}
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
          {counts.transferToken && (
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
