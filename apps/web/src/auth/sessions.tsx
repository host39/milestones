import type { SessionResponse } from "@rsauth/contracts";
import { activeSessions, endSessions } from "@web/api/sessions";
import { SectionStatus, useSection } from "@web/planning/task-section";
import { Modal } from "@web/workspace/controls";
import { useCallback, useState } from "react";

const dateTime = new Intl.DateTimeFormat(undefined, {
  dateStyle: "medium",
  timeStyle: "short",
});

type SessionDetails = Pick<
  SessionResponse,
  "id" | "current" | "userAgent" | "lastUsedAt" | "createdAt" | "ip"
>;

export type SessionAccess = {
  read: (signal: AbortSignal) => Promise<SessionDetails[] | null>;
  end: (signal: AbortSignal, id?: string) => Promise<void>;
  ended: (failure: unknown) => boolean;
  explain: (failure: unknown) => string | undefined;
};

function SessionRow({
  session,
  disabled,
  select,
}: {
  session: SessionDetails;
  disabled: boolean;
  select: () => void;
}) {
  return (
    <li>
      <div>
        {session.current && <strong>This Device</strong>}
        <p>{session.userAgent || "Device information unavailable"}</p>
        <dl className="session-times">
          <div>
            <dt>Last active</dt>
            <dd>
              <time dateTime={session.lastUsedAt}>
                {dateTime.format(new Date(session.lastUsedAt))}
              </time>
            </dd>
          </div>
          <div>
            <dt>Signed in</dt>
            <dd>
              <time dateTime={session.createdAt}>
                {dateTime.format(new Date(session.createdAt))}
              </time>
            </dd>
          </div>
          {session.ip && (
            <div>
              <dt>IP address</dt>
              <dd>{session.ip}</dd>
            </div>
          )}
        </dl>
      </div>
      {!session.current && (
        <button type="button" className="control" disabled={disabled} onClick={select}>
          End Session
        </button>
      )}
    </li>
  );
}

type Selection = { kind: "one"; session: SessionDetails } | { kind: "others" };

type SessionProps = {
  owner: string;
  expire: () => void;
  close: () => void;
};

export function SessionSettings(props: SessionProps) {
  return (
    <Modal title="Active Sessions" variant="small-dialog" close={props.close}>
      <div className="dialog-form">
        <SessionList {...props} backLabel="Back to Settings" />
      </div>
    </Modal>
  );
}

export function SessionList({
  owner,
  expire,
  close,
  backLabel,
  access,
}: SessionProps & { backLabel: string; access?: SessionAccess }) {
  const read = useCallback(
    (signal: AbortSignal) => (access ? access.read(signal) : activeSessions({ owner, signal })),
    [owner, access]
  );
  const { data, busy, error, change, retry } = useSection(
    read,
    expire,
    access?.explain,
    access?.ended
  );
  const [selection, setSelection] = useState<Selection>();
  const [notice, setNotice] = useState("");
  const hasOthers = data && data !== "failed" && data.some((session) => !session.current);
  const disabled = busy || !!selection;

  async function confirm() {
    if (!selection) return;
    const id = selection.kind === "one" ? selection.session.id : undefined;
    setNotice("");
    const ended = await change((signal) =>
      access ? access.end(signal, id) : endSessions({ owner, signal }, id)
    );
    if (!ended) return;
    setSelection(undefined);
    setNotice(id ? "Session ended." : "Other sessions ended.");
  }

  return (
    <section aria-label="Active Sessions">
      <div className="dialog-section">
        {data === null && <p>Session management is unavailable on this server.</p>}
        {(data === undefined || data === "failed") && (
          <SectionStatus data={data} name="active sessions" retry={retry} />
        )}
        {data && data !== "failed" && data.length === 0 && <p>No active sessions.</p>}
        {data && data !== "failed" && data.length > 0 && (
          <ul className="session-list" aria-label="Active sessions">
            {data.map((session) => (
              <SessionRow
                key={session.id}
                session={session}
                disabled={disabled}
                select={() => setSelection({ kind: "one", session })}
              />
            ))}
          </ul>
        )}
        {error && <p role="alert">{error}</p>}
        {notice && <p role="status">{notice}</p>}
        {selection && (
          <div>
            <p role="alert" className="session-confirmation">
              {selection.kind === "one"
                ? `Sign out ${selection.session.userAgent || "this device"}?`
                : "Sign out every other device and keep this one signed in?"}
            </p>
            <div className="form-actions">
              <button
                type="button"
                className="control"
                disabled={busy}
                onClick={() => setSelection(undefined)}
              >
                Cancel
              </button>
              <button
                type="button"
                className="danger"
                disabled={busy}
                onClick={() => void confirm()}
              >
                {selection.kind === "one" ? "Confirm End Session" : "Confirm End Other Sessions"}
              </button>
            </div>
          </div>
        )}
        <div className="form-actions">
          {hasOthers && (
            <button
              type="button"
              className="control"
              disabled={disabled}
              onClick={() => setSelection({ kind: "others" })}
            >
              End Other Sessions
            </button>
          )}
          <button type="button" className="control" disabled={busy} onClick={close}>
            {backLabel}
          </button>
        </div>
      </div>
    </section>
  );
}
