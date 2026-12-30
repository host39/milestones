import type { SearchHitDto } from "@milestones/contracts";
import {
  type Account,
  activeSessions,
  androidAssistant,
  changeAccess,
  code,
  endSessions,
  needsSession,
  openAccountManagement,
  passwordTransport,
  recoveryKey,
  repairServerKey,
  search as searchTitles,
  stayUnlocked,
} from "@web/android/api";
import { Backup } from "@web/android/backup";
import {
  AssistantPanel,
  type AssistantProject,
  type AssistantView,
  type CreationReview,
  useProvider,
} from "@web/assistant/panel";
import { PasswordSettings } from "@web/auth/password-settings";
import { type SessionAccess, SessionList } from "@web/auth/sessions";
import { PageTitle } from "@web/components/Layout/PageTitle";
import { readAppearance, saveAppearance, useAppearance } from "@web/planning/appearance";
import { PlanningSearch } from "@web/planning/search";
import { Modal } from "@web/workspace/controls";
import { Appearance, type AppearanceSettings } from "@web/workspace/dialogs";
import {
  AccountMenu,
  GoalPicker,
  MobileNav,
  Sidebar,
  type TreeProps,
} from "@web/workspace/navigation";
import { ArrowLeft } from "lucide-react";
import {
  type ComponentProps,
  type ReactElement,
  type ReactNode,
  type SubmitEvent,
  useCallback,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { Link } from "react-router-dom";

export function Wordmark() {
  return (
    <div className="wordmark">
      <span className="logo" aria-hidden />
      Milestones
    </div>
  );
}

type TaskHit = Extract<SearchHitDto, { kind: "task" }>;
type SettingsDialog = { kind: "settings" | "sessions" | "password"; draft: AppearanceSettings };
type Dialog =
  SettingsDialog | { kind: "help" | "picker" | "search" } | { kind: "assistant"; prompt: string };

function previewAppearance(dialog: Dialog | undefined, checking: ReactElement | null) {
  if (!checking && dialog && "draft" in dialog) return dialog.draft;
}

type Props = {
  account: Account;
  checking: ReactElement | null;
  title: string;
  /** Where Back leads. Home has nowhere to go back to. */
  back?: string;
  /** Buttons for this page in the top bar. */
  actions: ReactNode;
  tree: TreeProps;
  search: Pick<ComponentProps<typeof PlanningSearch<TaskHit>>, "openTask" | "session" | "context">;
  signOut: () => void;
  online: boolean;
  project?: AssistantProject;
  goal?: AssistantProject;
  view?: AssistantView;
  reviewCreation?: CreationReview;
  refresh: () => void;
  recheck: () => void;
  children: ReactNode;
};

/** Whether the next start unlocks an encrypted account without asking. */
function useStay(account: Account, verify: () => void) {
  const { encryption } = account;
  const [checked, setChecked] = useState(encryption.state === "unlocked" && encryption.stay);
  if (encryption.state !== "unlocked" || encryption.access === "server") return;
  async function change(next: boolean) {
    setChecked(next);
    try {
      await stayUnlocked(account, next);
    } catch (error) {
      setChecked(!next);
      if (needsSession(error)) verify();
    }
  }
  return { checked, change };
}

export function ReaderShell({
  account,
  checking,
  title,
  back,
  actions,
  tree,
  search,
  signOut,
  online,
  refresh,
  recheck,
  children,
  ...context
}: Props) {
  const [appearance, setAppearance] = useState(readAppearance);
  const assistant = useMemo(() => androidAssistant(account), [account]);
  const [dialog, setDialog] = useState<Dialog>();
  const provider = useProvider(assistant, online && !checking, dialog?.kind === "assistant");
  useAppearance(previewAppearance(dialog, checking) ?? appearance);
  const [mode, setMode] = useState<"export" | "import">();
  // A document picker can outlive its dialog. Only the same mounted reader
  // may act on a late denial, even if a different account is now signed in.
  const mounted = useRef(false);
  useLayoutEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  const verifySession = useCallback(() => {
    if (mounted.current) recheck();
  }, [recheck]);
  const stay = useStay(account, verifySession);
  const close = () => setDialog(undefined);
  const openSearch = online ? () => setDialog({ kind: "search" }) : undefined;
  const menu = (
    <AccountMenu
      name={account.displayName}
      settings={() => setDialog({ kind: "settings", draft: appearance })}
      help={() => setDialog({ kind: "help" })}
      signOut={signOut}
    />
  );

  return (
    <>
      {checking ?? (
        <div className="workspace planning android-reader">
          <PageTitle page={title} />
          <Sidebar {...tree} home={!back} search={openSearch} account={menu} />
          <main className="content">
            <div className="mobile-header">
              {back ? (
                <Link className="icon-button" aria-label="Back" to={back}>
                  <ArrowLeft size={18} aria-hidden />
                </Link>
              ) : (
                <span className="logo" aria-hidden />
              )}
              <strong>{title}</strong>
              {actions}
              {menu}
            </div>
            {children}
          </main>
          <MobileNav home={!back} goals={() => setDialog({ kind: "picker" })} search={openSearch} />
          {dialog?.kind === "picker" && <GoalPicker {...tree} close={close} />}
          {dialog?.kind === "search" && (
            <PlanningSearch
              {...search}
              find={(term, { offset }) => searchTitles(account, term, offset)}
              loadTask={async (hit) => hit}
              failure={searchFailure}
              ask={provider ? (prompt) => setDialog({ kind: "assistant", prompt }) : undefined}
              expire={verifySession}
              close={close}
            />
          )}
          {dialog?.kind === "assistant" && provider && (
            <AssistantPanel
              {...context}
              access={assistant}
              provider={provider}
              initialPrompt={dialog.prompt}
              close={close}
            />
          )}
          {!mode && dialog && "draft" in dialog && (
            <AccountSettings
              dialog={dialog}
              account={account}
              online={online}
              backup={setMode}
              stay={stay}
              open={setDialog}
              close={close}
              expire={verifySession}
              save={() => {
                saveAppearance(dialog.draft);
                setAppearance(dialog.draft);
                close();
              }}
            />
          )}
          {dialog?.kind === "help" && <Help close={close} />}
        </div>
      )}
      {mode && (
        <div className="android-reader">
          <Backup
            account={account}
            mode={mode}
            online={online}
            checking={Boolean(checking)}
            refresh={refresh}
            recheck={verifySession}
            close={() => setMode(undefined)}
          />
        </div>
      )}
    </>
  );
}

function searchFailure(error: unknown) {
  if (needsSession(error)) return "ended";
  if (code(error) === "QUERY") return "query";
}

function AndroidSessionSettings({
  account,
  online,
  expire,
  close,
}: {
  account: Account;
  online: boolean;
  expire: () => void;
  close: () => void;
}) {
  const { origin, owner } = account;
  const access = useMemo<SessionAccess>(
    () => ({
      read: () => activeSessions({ origin, owner }),
      end: (_signal, id) => endSessions({ origin, owner }, id),
      ended: needsSession,
      explain(failure) {
        if (code(failure) === "CURRENT_SESSION")
          return "Use Sign Out to end this device’s session.";
        if (code(failure) === "MISSING") return "This session has already ended.";
      },
    }),
    [origin, owner]
  );
  return (
    <Modal title="Active Sessions" close={close} variant="small-dialog reader-dialog">
      <div className="dialog-form">
        {online ? (
          <SessionList
            owner={owner}
            backLabel="Back to Settings"
            access={access}
            expire={expire}
            close={close}
          />
        ) : (
          <>
            <p>Reconnect to view active sessions.</p>
            <button type="button" className="control" onClick={close}>
              Back to Settings
            </button>
          </>
        )}
      </div>
    </Modal>
  );
}

function explainPassword(error: unknown) {
  switch (code(error)) {
    case "STEP_UP_REQUIRED":
    case "MFA_ENROLLMENT_REQUIRED":
      return "Open Milestones on the web to change your password with your second factor.";
    case "PASSWORD_PROVIDER_MANAGED":
      return "Change your password with your sign-in provider.";
    case "PASSWORD_SLOT_REFRESH_FAILED":
      return "Your password changed. Use a different unlock method if this phone asks you to unlock your data.";
    case "PASSWORD_CHANGE_UNAVAILABLE":
      return "Password changes are unavailable on this server.";
    case "ACCOUNT_CHANGE_BUSY":
      return "Another account change is running. Try again after it finishes.";
    case "PASSWORD_INPUT":
      return "Check your current password and try again.";
    case "DENIED":
    case "STALE":
      return "Sign in again to change your password.";
  }
}

function AccountSettings({
  account,
  dialog,
  online,
  backup,
  stay,
  open,
  close,
  expire,
  save,
}: {
  account: Account;
  dialog: SettingsDialog;
  online: boolean;
  backup: (mode: "export" | "import") => void;
  stay: ReturnType<typeof useStay>;
  open: (dialog: SettingsDialog) => void;
  close: () => void;
  expire: () => void;
  save: () => void;
}) {
  const { draft } = dialog;
  const settings = () => open({ kind: "settings", draft });
  if (dialog.kind === "sessions") {
    return (
      <AndroidSessionSettings
        key={`${account.origin}/${account.owner}`}
        account={account}
        online={online}
        expire={expire}
        close={settings}
      />
    );
  }
  if (dialog.kind === "password") {
    return (
      <PasswordSettings
        key={`${account.origin}/${account.owner}`}
        owner={account.owner}
        username={account.username}
        transport={passwordTransport(account)}
        explainFailure={(failure) => {
          if (needsSession(failure)) expire();
          return explainPassword(failure);
        }}
        close={settings}
      />
    );
  }
  const openAccount = online && account.encryption.state === "unlocked";
  return (
    <Settings
      account={account}
      appearance={draft}
      online={online}
      backup={openAccount ? backup : undefined}
      password={openAccount ? () => open({ kind: "password", draft }) : undefined}
      sessions={() => open({ kind: "sessions", draft })}
      expire={expire}
      stay={stay}
      preview={(draft) => open({ kind: "settings", draft })}
      close={close}
      save={save}
    />
  );
}

function ManageAccounts({ account, expire }: { account: Account; expire: () => void }) {
  const [error, setError] = useState<string>();
  const [opening, setOpening] = useState(false);

  async function open() {
    setOpening(true);
    setError(undefined);
    try {
      await openAccountManagement(account);
    } catch (failure) {
      if (needsSession(failure)) expire();
      else
        setError(
          code(failure) === "FORBIDDEN"
            ? "You don’t have permission to manage accounts."
            : "Couldn’t open the browser. Try again."
        );
    } finally {
      setOpening(false);
    }
  }

  return (
    <>
      <button type="button" className="control" disabled={opening} onClick={() => void open()}>
        Manage Accounts in Browser
      </button>
      <p>Sign in on the web and open Settings → Manage Accounts.</p>
      {error && <p role="alert">{error}</p>}
    </>
  );
}

function Settings({
  account,
  appearance,
  backup,
  password,
  online,
  sessions,
  expire,
  stay,
  preview,
  close,
  save,
}: {
  account: Account;
  appearance: AppearanceSettings;
  backup?: (mode: "export" | "import") => void;
  password?: () => void;
  online: boolean;
  sessions: () => void;
  expire: () => void;
  stay: ReturnType<typeof useStay>;
  preview: (appearance: AppearanceSettings) => void;
  close: () => void;
  save: () => void;
}) {
  return (
    <Modal title="Settings" close={close} variant="small-dialog reader-dialog">
      <div className="dialog-form">
        <dl className="detail-fields account-fields">
          <div>
            <dt>Account</dt>
            <dd>{account.displayName}</dd>
          </div>
          <div>
            <dt>Server</dt>
            <dd>{account.origin}</dd>
          </div>
        </dl>
        <Appearance data={appearance} save={preview} />
        {online && (
          <button type="button" className="control" onClick={sessions}>
            Active Sessions
          </button>
        )}
        {password && (
          <button type="button" className="control" onClick={password}>
            Change Password
          </button>
        )}
        {online && account.administrator && <ManageAccounts account={account} expire={expire} />}
        {online && account.encryption.state === "unlocked" && <VaultAccess account={account} />}
        {stay && (
          <label className="check-row">
            <input
              type="checkbox"
              checked={stay.checked}
              onChange={(event) => void stay.change(event.currentTarget.checked)}
            />
            Stay Unlocked on This Phone
          </label>
        )}
        {backup && (
          <>
            <button type="button" className="control" onClick={() => backup("export")}>
              Download Backup
            </button>
            <button type="button" className="control" onClick={() => backup("import")}>
              Import Backup
            </button>
          </>
        )}
        <div className="form-actions">
          <button type="button" className="control" onClick={close}>
            Cancel
          </button>
          <button type="button" className="primary" onClick={save}>
            Done
          </button>
        </div>
      </div>
    </Modal>
  );
}

function VaultAccess({ account }: { account: Account }) {
  const [current, setCurrent] = useState(account);
  const [newKey, setNewKey] = useState<string>();
  const [saved, setSaved] = useState(false);
  const [reopen, setReopen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState("");
  const { encryption } = current;
  if (encryption.state !== "unlocked") return null;

  async function run(change: () => Promise<void>) {
    setBusy(true);
    setNotice("");
    try {
      await change();
    } catch (error) {
      const problem = code(error);
      setNotice(
        problem === "RECOVERY_PENDING"
          ? "Finish reviewing your saved copy before changing who can open your data."
          : problem === "SHARING_UNAVAILABLE"
            ? "Finish updating shared spaces before changing who can open your data."
            : problem === "REAUTH_REQUIRED"
              ? "Sign out and sign in again before changing who can open your data."
              : "Could not update vault access. Refresh your account and try again."
      );
    } finally {
      setBusy(false);
    }
  }

  function makePrivate(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!newKey || !saved) return;
    const form = event.currentTarget;
    const fields = new FormData(form);
    const passphrase = String(fields.get("passphrase"));
    if (passphrase !== fields.get("confirmPassphrase")) {
      setNotice("The passphrases don’t match.");
      return;
    }
    if ([...passphrase.normalize("NFC")].length < 12 || passphrase.trim() === newKey) {
      setNotice("Use a different passphrase of at least 12 characters.");
      return;
    }
    form.reset();
    setSaved(false);
    void run(async () => {
      setCurrent(await changeAccess(current, { access: "end_to_end", key: newKey, passphrase }));
      setNewKey(undefined);
    });
  }

  return (
    <fieldset disabled={busy}>
      <legend>Encryption</legend>
      {encryption.access === "end_to_end" && <p>End-to-end encryption is enabled.</p>}
      {encryption.access === "end_to_end" && encryption.renewing && (
        <p role="status">
          Your device is still updating the keys for your account and shared spaces.
        </p>
      )}
      {encryption.access === "server" && !newKey && (
        <>
          <button
            type="button"
            className="control"
            onClick={() =>
              void run(async () => {
                setNewKey(await recoveryKey(current));
                setSaved(false);
              })
            }
          >
            Enable end-to-end encryption
          </button>
          <button
            type="button"
            className="control"
            onClick={() =>
              void run(async () => {
                await repairServerKey(current);
                setNotice("Server access repaired.");
              })
            }
          >
            Repair Server Access
          </button>
        </>
      )}
      {newKey && (
        <form method="post" onSubmit={makePrivate}>
          <p>
            Keep the recovery key and passphrase separately. You can use either to unlock your data.
          </p>
          <output>{newKey}</output>
          <label className="check-row">
            <input
              type="checkbox"
              checked={saved}
              onChange={(event) => setSaved(event.currentTarget.checked)}
            />
            I saved my recovery key
          </label>
          <label>
            Passphrase
            <input
              name="passphrase"
              type="password"
              autoComplete="new-password"
              maxLength={1024}
              required
            />
          </label>
          <label>
            Confirm Passphrase
            <input
              name="confirmPassphrase"
              type="password"
              autoComplete="new-password"
              maxLength={1024}
              required
            />
          </label>
          <button type="button" className="control" onClick={() => setNewKey(undefined)}>
            Cancel
          </button>
          <button type="submit" className="control" disabled={!saved}>
            Enable end-to-end encryption
          </button>
        </form>
      )}
      {encryption.access === "end_to_end" && !reopen && (
        <button type="button" className="control" onClick={() => setReopen(true)}>
          Allow the Server
        </button>
      )}
      {reopen && (
        <>
          <p>The server will be able to open your existing and future data.</p>
          <button type="button" className="control" onClick={() => setReopen(false)}>
            Cancel
          </button>
          <button
            type="button"
            className="control"
            onClick={() =>
              void run(async () => {
                setCurrent(await changeAccess(current, { access: "server" }));
                setReopen(false);
              })
            }
          >
            Allow the Server to Open My Data
          </button>
        </>
      )}
      {notice && <p role="status">{notice}</p>}
    </fieldset>
  );
}

function Help({ close }: { close: () => void }) {
  return (
    <Modal title="Help" close={close} variant="small-dialog reader-dialog">
      <div className="dialog-form">
        <section>
          <h3>Find Your Work</h3>
          <p>
            Tap Goals to browse every goal and project, or tick several to see them together. Tap
            Search to find a task by its title or ask AI.
          </p>
        </section>
        <section>
          <h3>Move a Board Card</h3>
          <p>Swipe between columns. Press and hold a card to drag it, or use its move button.</p>
        </section>
        <section>
          <h3>Adjust a Roadmap</h3>
          <p>Scroll the timeline, pinch to zoom, or tap a task bar to edit its dates.</p>
        </section>
      </div>
    </Modal>
  );
}
