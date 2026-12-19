import type { ProjectDto } from "@milestones/contracts";
import { ApiError } from "@web/api/errors";
import {
  changeProjectReader,
  needsShareSession,
  shareAccountId,
  sharedProjectPath,
} from "@web/api/sharing";
import { ConnectionStatus, type PlanningWriteAccess } from "@web/planning/connection";
import { Modal } from "@web/workspace/controls";
import { type FormEvent, useEffect, useRef, useState } from "react";
import { useHref } from "react-router-dom";

type ShareAccess = {
  owner: string;
  access: PlanningWriteAccess;
  expire: () => void;
};

export function ProjectShareAction({
  project,
  disabled,
  ...access
}: ShareAccess & { project?: ProjectDto; disabled: boolean }) {
  const [open, setOpen] = useState(false);
  if (!project) return null;
  const close = () => setOpen(false);
  return (
    <>
      <button type="button" className="control" disabled={disabled} onClick={() => setOpen(true)}>
        Share
      </button>
      {open && (
        <ShareProject
          {...access}
          project={project}
          close={close}
          expire={() => {
            close();
            access.expire();
          }}
        />
      )}
    </>
  );
}

function shareError(error: unknown) {
  return error instanceof ApiError && error.status === 404
    ? "That project or account is unavailable."
    : "Couldn’t update access. Try again.";
}

function ShareProject({
  project,
  owner,
  access,
  expire,
  close,
}: ShareAccess & {
  project: ProjectDto;
  close: () => void;
}) {
  const href = useHref(sharedProjectPath(project.id));
  const link = new URL(href, window.location.href).href;
  const [reader, setReader] = useState("");
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<{ message: string; error?: boolean }>();
  const active = useRef<AbortController | null>(null);

  useEffect(() => () => active.current?.abort(), []);

  function change(method: "PUT" | "DELETE") {
    if (active.current || !access.canWrite()) return;
    if (method === "PUT" && project.archived) return;
    const account = shareAccountId.safeParse(reader.trim().toLowerCase());
    if (!account.success || account.data === owner) {
      setNotice({ message: "Enter another account’s ID from Settings.", error: true });
      return;
    }
    void saveReader(method, account.data);
  }

  async function saveReader(method: "PUT" | "DELETE", readerId: string) {
    const request = new AbortController();
    active.current = request;
    setBusy(true);
    setNotice(undefined);
    try {
      await changeProjectReader(project.id, readerId, owner, method, request.signal);
      request.signal.throwIfAborted();
      setNotice({ message: method === "PUT" ? "Access granted." : "Access revoked." });
    } catch (error) {
      if (request.signal.aborted) return;
      if (needsShareSession(error)) {
        expire();
        return;
      }
      setNotice({ message: shareError(error), error: true });
    } finally {
      active.current = null;
      setBusy(false);
    }
  }

  function grant(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    change("PUT");
  }

  async function copy() {
    try {
      await navigator.clipboard.writeText(link);
      setNotice({ message: "Link copied." });
    } catch {
      setNotice({ message: "Select the link and copy it manually.", error: true });
    }
  }

  return (
    <Modal title="Share Project Summary" variant="small-dialog" close={close}>
      <form className="dialog-form" onSubmit={grant}>
        <ConnectionStatus availability={access.availability} />
        <label>
          Summary Link
          <input value={link} readOnly onFocus={(event) => event.currentTarget.select()} />
        </label>
        <p>Readers must sign in with an account you grant access to.</p>
        <button type="button" className="control" onClick={() => void copy()}>
          Copy Link
        </button>
        <label>
          Reader Account ID
          <input
            autoCapitalize="none"
            autoComplete="off"
            spellCheck={false}
            required
            value={reader}
            disabled={busy}
            onChange={(event) => {
              setReader(event.currentTarget.value);
              setNotice(undefined);
            }}
          />
        </label>
        <div className="form-actions">
          <button
            type="submit"
            className="primary"
            disabled={busy || project.archived || !access.canWrite()}
          >
            Grant Read Access
          </button>
          <button
            type="button"
            className="control"
            disabled={busy || !access.canWrite()}
            onClick={() => change("DELETE")}
          >
            Revoke Access
          </button>
        </div>
        {notice && <p role={notice.error ? "alert" : "status"}>{notice.message}</p>}
      </form>
    </Modal>
  );
}
