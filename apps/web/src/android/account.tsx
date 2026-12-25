import type { SearchHitDto } from "@milestones/contracts";
import {
  type Account,
  activeSessions,
  androidAssistant,
  code,
  endSessions,
  needsSession,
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
  useCallback,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { Link } from "react-router-dom";

const logo = new URL("../../../../docs/brand/logo/svg/milestones-icon.svg", import.meta.url).href;

export function Wordmark() {
  return (
    <div className="wordmark">
      <img src={logo} alt="" />
      Milestones
    </div>
  );
}

type TaskHit = Extract<SearchHitDto, { kind: "task" }>;
type Dialog =
  | { kind: "settings" | "sessions"; draft: AppearanceSettings }
  | { kind: "help" | "picker" | "search" }
  | { kind: "assistant"; prompt: string };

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
  if (encryption.state === "none") return;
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
                <img src={logo} alt="" />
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
          {!mode && dialog?.kind === "settings" && (
            <Settings
              account={account}
              appearance={dialog.draft}
              backup={online && account.encryption.state === "none" ? setMode : undefined}
              online={online}
              sessions={() => setDialog({ kind: "sessions", draft: dialog.draft })}
              stay={stay}
              preview={(draft) => setDialog({ kind: "settings", draft })}
              close={close}
              save={() => {
                saveAppearance(dialog.draft);
                setAppearance(dialog.draft);
                close();
              }}
            />
          )}
          {dialog?.kind === "sessions" && (
            <AndroidSessionSettings
              key={`${account.origin}/${account.owner}`}
              account={account}
              online={online}
              expire={verifySession}
              close={() => setDialog({ kind: "settings", draft: dialog.draft })}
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

function Settings({
  account,
  appearance,
  backup,
  online,
  sessions,
  stay,
  preview,
  close,
  save,
}: {
  account: Account;
  appearance: AppearanceSettings;
  backup?: (mode: "export" | "import") => void;
  online: boolean;
  sessions: () => void;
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
        {stay && (
          <>
            <label className="check-row">
              <input
                type="checkbox"
                checked={stay.checked}
                onChange={(event) => void stay.change(event.currentTarget.checked)}
              />
              Stay Unlocked on This Phone
            </label>
            <p className="hint">Your data is encrypted. Change how you unlock it on the web.</p>
          </>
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
