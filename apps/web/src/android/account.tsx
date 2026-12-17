import type { Account } from "@web/android/api";
import { PageTitle } from "@web/components/Layout/PageTitle";
import { readAppearance, saveAppearance, useAppearance } from "@web/planning/appearance";
import { Modal } from "@web/workspace/controls";
import { Appearance, type AppearanceSettings } from "@web/workspace/dialogs";
import { AccountMenu } from "@web/workspace/navigation";
import { type ReactElement, type ReactNode, useState } from "react";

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
  children,
}: {
  account: Account;
  checking: ReactElement | null;
  title: string;
  signOut: () => void;
  children: ReactNode;
}) {
  const [appearance, setAppearance] = useState(readAppearance);
  const [dialog, setDialog] = useState<
    { kind: "settings"; draft: AppearanceSettings } | { kind: "help" }
  >();
  useAppearance(!checking && dialog?.kind === "settings" ? dialog.draft : appearance);
  if (checking) return checking;
  const close = () => setDialog(undefined);

  return (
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
      </header>
      {children}
      {dialog?.kind === "settings" && (
        <Settings
          appearance={dialog.draft}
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
  );
}

function Settings({
  appearance,
  preview,
  close,
  save,
}: {
  appearance: AppearanceSettings;
  preview: (appearance: AppearanceSettings) => void;
  close: () => void;
  save: () => void;
}) {
  return (
    <Modal title="Settings" close={close} variant="small-dialog reader-dialog">
      <div className="dialog-form">
        <Appearance data={appearance} save={preview} />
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
