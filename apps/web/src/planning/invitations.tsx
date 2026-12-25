import type { InvitationDto } from "@milestones/contracts";
import { answerInvitation, listInvitations } from "@web/api/sharing";
import { explainKey, KeyPrompt, useKeyCheck } from "@web/encryption/people";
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
  const { data, busy, error, change } = useSection(read, expire, explainKey);
  const keys = useKeyCheck(change);
  if (!data || data === "failed" || (!data.length && !error)) return null;

  function answer({ id, owner: name }: InvitationDto, join: boolean) {
    void keys.run(
      name,
      (signal, confirmedContact) => answerInvitation(id, join, { owner, signal, confirmedContact }),
      () => join && joined()
    );
  }

  return (
    <section className="invitations" aria-label="Invitations">
      <ul>
        {data.map((invitation) => (
          <li key={invitation.id}>
            <p>
              <strong dir="auto">{invitation.owner}</strong>
              {invitation.ownerUsername && (
                <>
                  {" "}
                  <bdi>@{invitation.ownerUsername}</bdi>
                </>
              )}
              {invitation.savedName && (
                <>
                  {" "}
                  (saved as <bdi>{invitation.savedName}</bdi>)
                </>
              )}{" "}
              shares the {invitation.kind} <strong dir="auto">{invitation.title}</strong> with you
              to {invitation.role === "viewer" ? "view" : "edit"}
            </p>
            <button
              type="button"
              className="primary"
              disabled={busy}
              onClick={() => answer(invitation, true)}
            >
              Join
            </button>
            <button
              type="button"
              className="control"
              disabled={busy}
              onClick={() => answer(invitation, false)}
            >
              Decline
            </button>
          </li>
        ))}
      </ul>
      {keys.pending && <KeyPrompt key={keys.pending.check.code} {...keys.pending} busy={busy} />}
      {error && <p role="alert">{error}</p>}
    </section>
  );
}
