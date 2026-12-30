import type { UserResponse } from "@rsauth/contracts";
import { adminAccounts, manageAccount } from "@web/api/admin-accounts";
import { ApiError } from "@web/api/errors";
import { SectionStatus, useSection } from "@web/planning/task-section";
import { Modal } from "@web/workspace/controls";
import { useCallback, useState } from "react";

const pageSize = 25;

function accessMessage(error: unknown) {
  if (!(error instanceof ApiError)) return;
  switch (error.code) {
    case "STEP_UP_REQUIRED":
      return "Sign out and sign in again with your second factor to manage accounts.";
    case "MFA_ENROLLMENT_REQUIRED":
      return "Sign in again and set up your second factor to manage accounts.";
    case "FORBIDDEN":
      return "You don’t have permission to manage accounts.";
  }
}

function expired(error: unknown) {
  return (
    error instanceof ApiError &&
    (error.code === "ACCOUNT_CHANGED" || (error.status === 401 && !accessMessage(error)))
  );
}

type Props = { owner: string; close: () => void; expire: () => void };
type Action = "approve" | "disable" | "enable";
const actionLabel: Record<Action, string> = {
  approve: "Approve",
  disable: "Disable",
  enable: "Re-enable",
};

function AccountPage({
  owner,
  offset,
  setOffset,
  expire,
  close,
}: Props & { offset: number; setOffset: (offset: number) => void }) {
  const read = useCallback(
    async (signal: AbortSignal) => {
      try {
        return await adminAccounts({ owner, signal }, offset, pageSize);
      } catch (failure) {
        const message = accessMessage(failure);
        if (message) return { message };
        throw failure;
      }
    },
    [offset, owner]
  );
  const { data, busy, error, change, retry } = useSection(read, expire, accessMessage, expired);
  const [disabling, setDisabling] = useState<UserResponse>();
  const [notice, setNotice] = useState("");

  async function save(account: UserResponse, action: Action) {
    setNotice("");
    if (!(await change((signal) => manageAccount({ owner, signal }, account.id, action)))) return;
    setDisabling(undefined);
    setNotice(`Updated ${account.username}.`);
  }

  const page = data && data !== "failed" && "items" in data ? data : undefined;
  return (
    <div className="dialog-form">
      {(!data || data === "failed") && <SectionStatus data={data} name="accounts" retry={retry} />}
      {data && data !== "failed" && "message" in data && <p role="alert">{data.message}</p>}
      {page?.items.length === 0 && <p>No accounts on this page.</p>}
      {page && page.items.length > 0 && (
        <ul className="session-list" aria-label="Accounts">
          {page.items.map((account) => {
            const action = account.disabled ? "enable" : account.pending ? "approve" : "disable";
            return (
              <li key={account.id}>
                <div>
                  <strong>{account.displayName}</strong>
                  <p>
                    {account.username}
                    {account.id === owner ? " (you)" : ""}
                  </p>
                  <p>
                    {account.disabled
                      ? "Disabled"
                      : account.pending
                        ? "Awaiting approval"
                        : "Active"}
                  </p>
                </div>
                {account.id !== owner && (
                  <button
                    type="button"
                    className="control"
                    aria-label={`${actionLabel[action]} ${account.username}`}
                    disabled={busy || !!disabling}
                    onClick={() =>
                      action === "disable" ? setDisabling(account) : void save(account, action)
                    }
                  >
                    {actionLabel[action]}
                  </button>
                )}
              </li>
            );
          })}
        </ul>
      )}
      {error && <p role="alert">{error}</p>}
      {notice && <p role="status">{notice}</p>}
      {disabling && (
        <div>
          <p>Disable {disabling.username} and end their active sessions?</p>
          <div className="form-actions">
            <button
              type="button"
              className="control"
              disabled={busy}
              onClick={() => setDisabling(undefined)}
            >
              Cancel
            </button>
            <button
              type="button"
              className="danger"
              disabled={busy}
              onClick={() => void save(disabling, "disable")}
            >
              Confirm Disable
            </button>
          </div>
        </div>
      )}
      <div className="form-actions">
        {page && offset > 0 && (
          <button
            type="button"
            className="control"
            disabled={busy || !!disabling}
            onClick={() => setOffset(offset - pageSize)}
          >
            Previous
          </button>
        )}
        {page && page.total > offset + pageSize && (
          <button
            type="button"
            className="control"
            disabled={busy || !!disabling}
            onClick={() => setOffset(offset + pageSize)}
          >
            Next
          </button>
        )}
        <button type="button" className="control" onClick={close}>
          Back to Settings
        </button>
      </div>
    </div>
  );
}

export function AdminAccountSettings(props: Props) {
  const [offset, setOffset] = useState(0);
  return (
    <Modal title="Manage Accounts" variant="small-dialog" close={props.close}>
      <AccountPage key={offset} {...props} offset={offset} setOffset={setOffset} />
    </Modal>
  );
}
