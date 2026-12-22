import type { InvitationDto } from "@milestones/contracts";
import { answerInvitation, listInvitations } from "@web/api/sharing";
import { useSection } from "@web/planning/task-section";
import { useCallback } from "react";

/** The goals and projects others invite this account to, each to join or decline. */
export function Invitations({
  owner,
  refreshed,
  joined,
  expire,
}: {
  owner: string;
  /** Changes whenever the page reads the workspace again. */
  refreshed: unknown;
  joined: () => void;
  expire: () => void;
}) {
  // biome-ignore lint/correctness/useExhaustiveDependencies: a refresh reads the invitations again
  const read = useCallback(
    (signal: AbortSignal) => listInvitations({ owner, signal }),
    [owner, refreshed]
  );
  const { data, busy, error, change } = useSection(read, expire);
  if (!data || data === "failed" || (!data.length && !error)) return null;

  async function answer({ id }: InvitationDto, join: boolean) {
    const saved = await change((signal) => answerInvitation(id, join, { owner, signal }));
    if (saved && join) joined();
  }

  return (
    <section className="invitations" aria-label="Invitations">
      <ul>
        {data.map((invitation) => (
          <li key={invitation.id}>
            <p>
              <strong dir="auto">{invitation.owner}</strong> shares the {invitation.kind}{" "}
              <strong dir="auto">{invitation.title}</strong> with you to{" "}
              {invitation.role === "viewer" ? "view" : "edit"}
            </p>
            <button
              type="button"
              className="primary"
              disabled={busy}
              onClick={() => void answer(invitation, true)}
            >
              Join
            </button>
            <button
              type="button"
              className="control"
              disabled={busy}
              onClick={() => void answer(invitation, false)}
            >
              Decline
            </button>
          </li>
        ))}
      </ul>
      {error && <p role="alert">{error}</p>}
    </section>
  );
}
