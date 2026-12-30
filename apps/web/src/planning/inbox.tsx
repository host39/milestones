import type { NotificationDto, NotificationSettingsDto } from "@milestones/contracts";
import {
  listNotifications,
  markNotification,
  readNotificationSettings,
  readNotifications,
  saveNotificationSettings,
} from "@web/api/notifications";
import { listInvitations } from "@web/api/sharing";
import { accountSharingVisible } from "@web/config";
import { Invitations } from "@web/planning/invitations";
import { Pagination, pageSize } from "@web/planning/pagination";
import { SectionStatus, useSection } from "@web/planning/task-section";
import { Modal } from "@web/workspace/controls";
import { taskUrl } from "@web/workspace/navigation";
import { Mail, MailOpen } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { Link } from "react-router-dom";

const when = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });
const verbs = {
  assigned: "assigned you to",
  mentioned: "mentioned you in",
  commented: "commented on",
} satisfies Record<NotificationDto["kind"], string>;
const kinds = [
  ["assigned", "Someone assigns me"],
  ["mentioned", "Someone mentions me"],
  ["commented", "Someone comments on my tasks"],
] as const;

/**
 * How much waits in the inbox. No count hides it from someone who never got anything. It only
 * decorates the page, so a failed read leaves it as it was.
 */
export function useInboxCount(owner: string, refreshed: unknown) {
  const [count, setCount] = useState<number>();
  const [reads, setReads] = useState(0);
  // biome-ignore lint/correctness/useExhaustiveDependencies: a refresh counts again
  useEffect(() => {
    if (!refreshed) return;
    const request = new AbortController();
    const { signal } = request;
    async function read() {
      const [invitations, any] = await Promise.all([
        accountSharingVisible ? listInvitations({ owner, signal }) : [],
        listNotifications({ limit: 1, offset: 0 }, { owner, signal }),
      ]);
      if (!any.total) return invitations.length || undefined;
      const unread = await listNotifications(
        { limit: 1, offset: 0, unread: true },
        { owner, signal }
      );
      return invitations.length + unread.total;
    }
    void read().then(
      (next) => {
        if (!signal.aborted) setCount(next);
      },
      () => undefined
    );
    return () => request.abort();
  }, [owner, refreshed, reads]);
  return { count, recount: () => setReads(reads + 1) };
}

/** Invitations, assignments, mentions and comments for the account. */
export function Inbox({
  owner,
  joined,
  expire,
  close,
}: {
  owner: string;
  joined: () => void;
  expire: () => void;
  close: () => void;
}) {
  const [offset, setOffset] = useState(0);
  const read = useCallback(
    (signal: AbortSignal) => listNotifications({ limit: pageSize, offset }, { owner, signal }),
    [owner, offset]
  );
  const { data, busy, error, change, retry } = useSection(read, expire);
  const mark = (item: NotificationDto, next: boolean) =>
    change((signal) => markNotification(item.id, next, { owner, signal }));

  function list() {
    if (!data || data === "failed")
      return <SectionStatus data={data} name="notifications" retry={retry} />;
    if (!data.items.length) return <p className="empty">No notifications</p>;
    return (
      <>
        <button
          type="button"
          className="control"
          disabled={busy || data.items.every((item) => item.read)}
          onClick={() => void change((signal) => readNotifications({ owner, signal }))}
        >
          Mark All Read
        </button>
        <ul className="inbox-list" aria-label="Notifications">
          {data.items.map((item) => (
            <li key={item.id} data-unread={!item.read}>
              <span>
                <span>
                  <bdi>{item.actor ?? "Someone"}</bdi>
                  {item.actor && item.actorUsername && (
                    <>
                      {" "}
                      <bdi>@{item.actorUsername}</bdi>
                    </>
                  )}
                  {item.actor && item.savedName && (
                    <>
                      {" "}
                      (saved as <bdi>{item.savedName}</bdi>)
                    </>
                  )}{" "}
                  {verbs[item.kind]}{" "}
                  <Link
                    to={taskUrl(item.taskId)}
                    dir="auto"
                    onClick={() => {
                      if (!item.read)
                        void markNotification(item.id, true, {
                          owner,
                          signal: AbortSignal.timeout(10_000),
                        }).catch(() => undefined);
                      close();
                    }}
                  >
                    {item.taskTitle}
                  </Link>
                </span>
                <small>
                  {item.projectTitle},{" "}
                  <time dateTime={item.createdAt}>{when.format(new Date(item.createdAt))}</time>
                </small>
              </span>
              <button
                type="button"
                className="icon-button"
                aria-label={`Mark ${item.taskTitle} ${item.read ? "unread" : "read"}`}
                title={item.read ? "Mark Unread" : "Mark Read"}
                disabled={busy}
                onClick={() => void mark(item, !item.read)}
              >
                {item.read ? <Mail size={16} aria-hidden /> : <MailOpen size={16} aria-hidden />}
              </button>
            </li>
          ))}
        </ul>
        <Pagination offset={offset} total={data.total} select={setOffset} disabled={busy} />
      </>
    );
  }

  return (
    <Modal title="Inbox" variant="small-dialog" close={close}>
      <div className="dialog-form">
        {accountSharingVisible && (
          <Invitations owner={owner} refreshed={undefined} joined={joined} expire={expire} />
        )}
        {list()}
        {error && <p role="alert">{error}</p>}
        <InboxSettings owner={owner} expire={expire} />
      </div>
    </Modal>
  );
}

function useSettings(owner: string, expire: () => void) {
  const read = useCallback(
    (signal: AbortSignal) => readNotificationSettings({ owner, signal }),
    [owner]
  );
  const section = useSection(read, expire);
  const save = (settings: NotificationSettingsDto) =>
    void section.change((signal) => saveNotificationSettings(settings, { owner, signal }));
  return { ...section, save };
}

function InboxSettings({ owner, expire }: { owner: string; expire: () => void }) {
  const { data, busy, error, retry, save } = useSettings(owner, expire);
  return (
    <details>
      <summary>Tell Me When</summary>
      {!data || data === "failed" ? (
        <SectionStatus data={data} name="settings" retry={retry} />
      ) : (
        kinds.map(([kind, label]) => (
          <label key={kind} className="check-row">
            <input
              type="checkbox"
              checked={data[kind]}
              disabled={busy}
              onChange={(event) => save({ ...data, [kind]: event.currentTarget.checked })}
            />
            {label}
          </label>
        ))
      )}
      {error && <p role="alert">{error}</p>}
    </details>
  );
}

/** Turns the notifications of one project off for this account. */
export function MuteProject({
  project,
  owner,
  expire,
}: {
  project: string;
  owner: string;
  expire: () => void;
}) {
  const { data, busy, error, save } = useSettings(owner, expire);
  if (!data || data === "failed") return null;
  const others = data.mutedProjects.filter((id) => id !== project);
  return (
    <>
      <label className="check-row">
        <input
          type="checkbox"
          checked={others.length < data.mutedProjects.length}
          disabled={busy}
          onChange={(event) =>
            save({
              ...data,
              mutedProjects: event.currentTarget.checked ? [...others, project] : others,
            })
          }
        />
        Mute notifications from this project
      </label>
      {error && <p role="alert">{error}</p>}
    </>
  );
}
