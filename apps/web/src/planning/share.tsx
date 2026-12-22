import type { MemberDto, RoleDto } from "@milestones/contracts";
import { ApiError } from "@web/api/errors";
import {
  changeRole,
  inviteMember,
  listMembers,
  removeMember,
  type SharedItem,
} from "@web/api/sharing";
import { explainKey, KeyPrompt, useKeyCheck } from "@web/encryption/people";
import { ConnectionStatus, type PlanningWriteAccess } from "@web/planning/connection";
import { MuteProject } from "@web/planning/inbox";
import { isShared } from "@web/planning/people";
import { SectionStatus, useSection } from "@web/planning/task-section";
import { Modal } from "@web/workspace/controls";
import { UserMinus, Users } from "lucide-react";
import { type FormEvent, useCallback, useState } from "react";

type MemberRole = Exclude<RoleDto, "owner">;
type Props = {
  item: SharedItem;
  role: RoleDto;
  owner: string;
  access: PlanningWriteAccess;
  expire: () => void;
  /** Someone joined, left or changed role. */
  changed: () => void;
  /** This account left. */
  left: () => void;
};

const roleNames = { owner: "Owner", editor: "Can Edit", viewer: "Can View" };

/** Who is in a goal or project. Its owner invites, changes and removes people; the others can leave. */
export function ShareAction({ disabled, ...props }: Props & { disabled: boolean }) {
  const [open, setOpen] = useState(false);
  const { changed } = props;
  const label = props.role === "owner" ? "Share" : "People";
  return (
    <>
      <button type="button" className="control" disabled={disabled} onClick={() => setOpen(true)}>
        <Users size={15} aria-hidden /> {label}
      </button>
      {open && (
        <Modal
          title={props.role === "owner" ? `Share ${props.item.title}` : "People"}
          variant="small-dialog"
          close={() => {
            setOpen(false);
            changed();
          }}
        >
          <People {...props} />
        </Modal>
      )}
    </>
  );
}

function explain(error: unknown) {
  const key = explainKey(error);
  if (key !== undefined) return key;
  if (error instanceof ApiError && [400, 422].includes(error.status)) return error.message;
}

function People({ item, role, owner, access, expire, left }: Props) {
  const { kind, id } = item;
  const read = useCallback(
    (signal: AbortSignal) => listMembers({ kind, id }, { owner, signal }),
    [kind, id, owner]
  );
  const { data, busy, error, change, retry } = useSection(read, expire, explain);
  const keys = useKeyCheck(change);
  if (access.availability)
    return (
      <div className="dialog-form">
        <ConnectionStatus availability={access.availability} />
      </div>
    );
  if (!data || data === "failed")
    return (
      <div className="dialog-form">
        <SectionStatus data={data} name="people" retry={retry} />
      </div>
    );
  const you = data.find((member) => member.you);
  const owns = role === "owner";
  return (
    <div className="dialog-form">
      {owns && (
        <Invite
          busy={busy}
          invite={(account, chosen) =>
            keys.run(account, (signal) =>
              inviteMember(item, { account, role: chosen }, { owner, signal })
            )
          }
        />
      )}
      {keys.pending && <KeyPrompt key={keys.pending.check.code} {...keys.pending} busy={busy} />}
      <ul className="people-list" aria-label="People">
        {data.map((member) => (
          <li key={member.id}>
            <span>
              <strong dir="auto">{member.name}</strong>
              {memberNote(member) && <small>{memberNote(member)}</small>}
            </span>
            {owns && member.role !== "owner" && !member.inherited ? (
              <>
                <RoleSelect
                  label={`What ${member.name} can do`}
                  value={member.role}
                  disabled={busy}
                  change={(next) =>
                    void change((signal) =>
                      changeRole(item, member.id, { role: next }, { owner, signal })
                    )
                  }
                />
                <button
                  type="button"
                  className="icon-button"
                  aria-label={`Remove ${member.name}`}
                  title="Remove"
                  disabled={busy}
                  onClick={() =>
                    void change((signal) => removeMember(item, member.id, { owner, signal }))
                  }
                >
                  <UserMinus size={16} aria-hidden />
                </button>
              </>
            ) : (
              <small>{roleNames[member.role]}</small>
            )}
          </li>
        ))}
      </ul>
      {error && <p role="alert">{error}</p>}
      <p className="hint">
        {kind === "goal"
          ? "Everyone here sees every project in this goal, with its tasks, files and comments."
          : "Everyone here sees the project with its tasks, files and comments."}
      </p>
      {kind === "project" && isShared(data) && (
        <MuteProject project={id} owner={owner} expire={expire} />
      )}
      {!owns && you && !you.inherited && (
        <button
          type="button"
          className="control"
          disabled={busy}
          onClick={() =>
            void change(async (signal) => {
              await removeMember(item, you.id, { owner, signal });
              left();
            })
          }
        >
          Leave {kind === "goal" ? "Goal" : "Project"}
        </button>
      )}
    </div>
  );
}

function memberNote({ you, joined, inherited }: MemberDto) {
  if (you) return "You";
  if (!joined) return "Invited";
  return inherited ? "Through the Goal" : undefined;
}

function Invite({
  busy,
  invite,
}: {
  busy: boolean;
  invite: (account: string, role: MemberRole) => Promise<boolean>;
}) {
  const [account, setAccount] = useState("");
  const [role, setRole] = useState<MemberRole>("editor");
  async function submit(event: FormEvent) {
    event.preventDefault();
    if (account.trim() && (await invite(account.trim(), role))) setAccount("");
  }
  return (
    <form className="invite-form" onSubmit={(event) => void submit(event)}>
      <label>
        Invite by Username or Email
        <input
          autoCapitalize="none"
          autoComplete="off"
          spellCheck={false}
          maxLength={254}
          value={account}
          onChange={(event) => setAccount(event.currentTarget.value)}
        />
      </label>
      <RoleSelect label="What they can do" value={role} change={setRole} />
      <button type="submit" className="primary" disabled={busy || !account.trim()}>
        Invite
      </button>
    </form>
  );
}

function RoleSelect({
  label,
  value,
  disabled,
  change,
}: {
  label: string;
  value: MemberRole;
  disabled?: boolean;
  change: (role: MemberRole) => void;
}) {
  return (
    <select
      aria-label={label}
      value={value}
      disabled={disabled}
      onChange={(event) => change(event.currentTarget.value === "viewer" ? "viewer" : "editor")}
    >
      <option value="editor">{roleNames.editor}</option>
      <option value="viewer">{roleNames.viewer}</option>
    </select>
  );
}
