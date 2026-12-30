import type { UserResponse } from "@rsauth/contracts";
import { readSetup } from "@web/auth/api";
import { PasswordSettings } from "@web/auth/password-settings";
import { RecoveryEmail } from "@web/auth/recovery-email";
import { SessionSettings } from "@web/auth/sessions";
import { EncryptionSettings } from "@web/encryption/settings";
import { saveAppearance } from "@web/planning/appearance";
import { Backup, type BackupAccess } from "@web/planning/backup";
import { ConnectedApps } from "@web/planning/connected-apps";
import { Modal } from "@web/workspace/controls";
import { Appearance, type AppearanceSettings } from "@web/workspace/dialogs";
import { useEffect, useState } from "react";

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
  refreshAccount,
  close,
}: {
  account: Account;
  appearance: AppearanceSettings;
  setAppearance: (settings: AppearanceSettings) => void;
  backup: BackupAccess;
  refreshAccount: () => void;
  close: () => void;
}) {
  const [screen, setScreen] = useState<
    "export" | "import" | "apps" | "encryption" | "sessions" | "password" | "recovery-email"
  >();
  const verified = backup.connection.phase === "verified";
  const [verifiedEmail, setVerifiedEmail] = useState<string>();
  const email = verifiedEmail ?? account.email;
  const [recovery, setRecovery] = useState(false);
  useEffect(() => {
    if (!verified) return;
    const controller = new AbortController();
    void readSetup(controller.signal).then(
      (setup) => setRecovery(setup.passwordRecovery),
      () => undefined
    );
    return () => controller.abort();
  }, [verified]);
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
  if (screen === "recovery-email")
    return (
      <RecoveryEmail
        account={{ ...account, email }}
        verified={(address) => {
          setVerifiedEmail(address);
          refreshAccount();
        }}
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
  if (screen) return <Backup {...backup} username={account.username} mode={screen} close={back} />;
  return (
    <Modal title="Settings" variant="small-dialog" close={close}>
      <div className="dialog-form">
        {verified && <AccountDetails account={{ ...account, email }} />}
        <Appearance data={appearance} save={setAppearance} />
        {verified && (
          <button type="button" className="control" onClick={() => setScreen("encryption")}>
            Encryption
          </button>
        )}
        {verified && (
          <>
            <button type="button" className="control" onClick={() => setScreen("password")}>
              Change Password
            </button>
            {recovery && (
              <button type="button" className="control" onClick={() => setScreen("recovery-email")}>
                Recovery Email
              </button>
            )}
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
