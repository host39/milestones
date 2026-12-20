import { type Account, androidAssistant } from "@web/android/api";
import { Backup } from "@web/android/backup";
import {
  Assistant,
  type AssistantProject,
  type AssistantView,
  type CreationReview,
} from "@web/assistant/panel";
import { PageTitle } from "@web/components/Layout/PageTitle";
import { readAppearance, saveAppearance, useAppearance } from "@web/planning/appearance";
import { Modal } from "@web/workspace/controls";
import { Appearance, type AppearanceSettings } from "@web/workspace/dialogs";
import { AccountMenu } from "@web/workspace/navigation";
import {
  type ReactElement,
  type ReactNode,
  useCallback,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";

const logo = new URL("../../../../docs/brand/logo/svg/milestones-icon.svg", import.meta.url).href;

export function Wordmark() {
  return (
    <div className="wordmark">
      <img src={logo} alt="" />
      Milestones
    </div>
  );
}

export function ReaderShell({
  account,
  checking,
  title,
  signOut,
  online,
  project,
  goal,
  view,
  reviewCreation,
  refresh,
  recheck,
  children,
}: {
  account: Account;
  checking: ReactElement | null;
  title: string;
  signOut: () => void;
  online: boolean;
  project?: AssistantProject;
  goal?: AssistantProject;
  view?: AssistantView;
  reviewCreation?: CreationReview;
  refresh: () => void;
  recheck: () => void;
  children: ReactNode;
}) {
  const [appearance, setAppearance] = useState(readAppearance);
  const assistant = useMemo(() => androidAssistant(account), [account]);
  const [dialog, setDialog] = useState<
    { kind: "settings"; draft: AppearanceSettings } | { kind: "help" }
  >();
  useAppearance(!checking && dialog?.kind === "settings" ? dialog.draft : appearance);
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
  const close = () => setDialog(undefined);

  return (
    <>
      {checking ?? (
        <main className="content android-reader">
          <PageTitle page={title} />
          <header className="reader-header">
            <div className="reader-header-row">
              <Wordmark />
              <AccountMenu
                name={account.displayName}
                settings={() => setDialog({ kind: "settings", draft: appearance })}
                help={() => setDialog({ kind: "help" })}
                signOut={signOut}
              />
            </div>
            <p className="reader-server">{account.origin}</p>
            <Assistant
              access={assistant}
              enabled={online}
              project={project}
              view={view}
              goal={goal?.id === "unassigned" ? undefined : goal}
              reviewCreation={reviewCreation}
            />
          </header>
          {children}
          {!mode && dialog?.kind === "settings" && (
            <Settings
              appearance={dialog.draft}
              backup={online ? setMode : undefined}
              preview={(draft) => setDialog({ kind: "settings", draft })}
              close={close}
              save={() => {
                saveAppearance(dialog.draft);
                setAppearance(dialog.draft);
                close();
              }}
            />
          )}
          {dialog?.kind === "help" && <Help close={close} />}
        </main>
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

function Settings({
  appearance,
  backup,
  preview,
  close,
  save,
}: {
  appearance: AppearanceSettings;
  backup?: (mode: "export" | "import") => void;
  preview: (appearance: AppearanceSettings) => void;
  close: () => void;
  save: () => void;
}) {
  return (
    <Modal title="Settings" close={close} variant="small-dialog reader-dialog">
      <div className="dialog-form">
        <Appearance data={appearance} save={preview} />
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
          <p>Open a goal to see its projects, or tap All Projects to browse the full list.</p>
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
