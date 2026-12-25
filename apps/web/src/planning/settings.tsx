import type { UserResponse } from "@rsauth/contracts";
import { isEncrypted } from "@web/api/browser";
import { PasswordSettings } from "@web/auth/password-settings";
import { SessionSettings } from "@web/auth/sessions";
import { EncryptionSettings } from "@web/encryption/settings";
import { saveAppearance } from "@web/planning/appearance";
import { Backup, type BackupAccess } from "@web/planning/backup";
import { ConnectedApps } from "@web/planning/connected-apps";
import { Modal } from "@web/workspace/controls";
import { Appearance, type AppearanceSettings } from "@web/workspace/dialogs";
import { useState } from "react";

export type Account = Pick<UserResponse, "id" | "displayName" | "username" | "email">;

function AccountDetails({ account }: { account: Account }) {
  return (
    <section>
      <h3>Account</h3>
      <dl className="detail-fields account-fields">
        <div>
          <dt>Display Name</dt>
          <dd>{account.displayName}</dd>
        </div>
        <div>
          <dt>Username</dt>
          <dd>{account.username}</dd>
        </div>
        <div>
          <dt>Account ID</dt>
          <dd>{account.id}</dd>
        </div>
        {account.email && (
          <div>
            <dt>Verified Email</dt>
            <dd>{account.email}</dd>
          </div>
        )}
      </dl>
    </section>
  );
}

export function Settings({
  account,
  appearance,
  setAppearance,
  backup,
  close,
}: {
  account: Account;
  appearance: AppearanceSettings;
  setAppearance: (settings: AppearanceSettings) => void;
  backup: BackupAccess;
  close: () => void;
}) {
  const [screen, setScreen] = useState<
    "export" | "import" | "apps" | "encryption" | "sessions" | "password"
  >();
  const verified = backup.connection.phase === "verified";
  const back = () => setScreen(undefined);
  if (screen === "sessions")
    return <SessionSettings owner={account.id} expire={backup.expire} close={back} />;
  if (screen === "password")
    return (
      <PasswordSettings
        key={account.id}
        owner={account.id}
        username={account.username}
        close={back}
      />
    );
  if (screen === "encryption")
    return (
      <EncryptionSettings
        account={{ id: account.id, name: account.displayName, username: account.username }}
        expire={backup.expire}
        close={back}
      />
    );
  if (screen === "apps")
    return (
      <ConnectedApps
        owner={account.id}
        projects={backup.projects}
        expire={backup.expire}
        close={back}
      />
    );
  if (screen)
    return (
      <Backup
        {...backup}
        owner={account.id}
        username={account.username}
        mode={screen}
        close={back}
      />
    );
  return (
    <Modal title="Settings" variant="small-dialog" close={close}>
      <div className="dialog-form">
        {verified && <AccountDetails account={account} />}
        <Appearance data={appearance} save={setAppearance} />
        {verified && (
          <button type="button" className="control" onClick={() => setScreen("encryption")}>
            Encryption
          </button>
        )}
        {verified && !isEncrypted() && (
          <>
            <button type="button" className="control" onClick={() => setScreen("password")}>
              Change Password
            </button>
            <button type="button" className="control" onClick={() => setScreen("apps")}>
              Connected AI Apps
            </button>
          </>
        )}
        {verified && (
          <>
            <button type="button" className="control" onClick={() => setScreen("sessions")}>
              Active Sessions
            </button>
            <button type="button" className="control" onClick={() => setScreen("export")}>
              Download Backup
            </button>
            <button type="button" className="control" onClick={() => setScreen("import")}>
              Import Backup
            </button>
          </>
        )}
        <button
          type="button"
          className="primary"
          onClick={() => {
            saveAppearance(appearance);
            close();
          }}
        >
          Done
        </button>
      </div>
    </Modal>
  );
}
