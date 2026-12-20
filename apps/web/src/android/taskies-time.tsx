import {
  type Account,
  type AndroidTimeLink,
  readTaskiesTimeEntries,
  readTaskiesTimeLinks,
} from "@web/android/api";
import { TaskiesTimeDisclosure } from "@web/planning/taskies-time";
import { useCallback, useEffect, useState } from "react";

type Props = {
  account: Account;
  project: string;
  task: string;
  sessionError: (error: unknown) => boolean;
};

export function AndroidTaskTime(props: Props) {
  const [open, setOpen] = useState(false);
  return (
    <details className="dialog-form" onToggle={(event) => setOpen(event.currentTarget.open)}>
      <summary>Taskies Time</summary>
      {open && <TimeLinks {...props} />}
    </details>
  );
}

function TimeLinks({ account, project, task, sessionError }: Props) {
  const [links, setLinks] = useState<AndroidTimeLink[] | "failed">();
  useEffect(() => {
    let current = true;
    void readTaskiesTimeLinks(account, project, task).then(
      (links) => {
        if (current) setLinks(links);
      },
      (error: unknown) => {
        if (current && !sessionError(error)) setLinks("failed");
      }
    );
    return () => {
      current = false;
    };
  }, [account, project, task, sessionError]);
  if (links === "failed") return <p role="alert">Couldn’t load linked Taskies time.</p>;
  if (!links) return <p role="status">Loading linked Taskies time…</p>;
  if (!links.length) return <p>No imported Taskies time for this task.</p>;
  return links.map((link) => (
    <LinkedEntries
      key={JSON.stringify([link.server, link.id])}
      account={account}
      project={project}
      task={task}
      sessionError={sessionError}
      link={link}
    />
  ));
}

function LinkedEntries({
  account,
  project,
  task,
  sessionError,
  link,
}: Props & { link: AndroidTimeLink }) {
  const load = useCallback(
    () => readTaskiesTimeEntries(account, project, task, link),
    [account, project, task, link]
  );
  return (
    <section aria-label={`Time imported from ${link.server}`}>
      <p>{link.server}</p>
      <TaskiesTimeDisclosure entryCount={link.entryCount} load={load} handleError={sessionError} />
    </section>
  );
}
