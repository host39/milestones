import type { SharedProjectDto } from "@milestones/contracts";
import { ApiError } from "@web/api/errors";
import { needsShareSession, readSharedProject, shareAccountId } from "@web/api/sharing";
import { messages } from "@web/auth/messages";
import { PageTitle } from "@web/components/Layout/PageTitle";
import type { PlanningConnection } from "@web/planning/data";
import { useCallback, useEffect, useRef, useState } from "react";
import { Link } from "react-router-dom";

type Result =
  { kind: "loading" | "unavailable" | "error" } | { kind: "ready"; summary: SharedProjectDto };

const statuses = { open: "Open", inProgress: "In Progress", completed: "Completed" };

export default function SharedProject({
  id,
  owner,
  connection,
  recheck,
  signOut,
  logoutFailed,
}: {
  id: string;
  owner: string;
  connection: PlanningConnection;
  recheck: () => void;
  signOut: () => void;
  logoutFailed: boolean;
}) {
  const project = shareAccountId.safeParse(id);
  return (
    <main className="auth">
      <div className="auth-panel">
        <Link to="/" className="wordmark">
          Milestones
        </Link>
        <PageTitle page="Shared Project Summary" />
        {project.success && connection.phase === "verified" ? (
          <Summary id={project.data} owner={owner} recheck={recheck} />
        ) : (
          <>
            <h1>Shared Project Summary</h1>
            <p role="status">
              {!project.success
                ? "This shared project is unavailable."
                : connection.phase === "offline"
                  ? "Reconnect to view this project."
                  : "Checking your account…"}
            </p>
          </>
        )}
        {logoutFailed && <p role="alert">{messages.logoutFailed}</p>}
        <button type="button" className="control" onClick={signOut}>
          {messages.signOut}
        </button>
      </div>
    </main>
  );
}

function Summary({ id, owner, recheck }: { id: string; owner: string; recheck: () => void }) {
  const [result, setResult] = useState<Result>({ kind: "loading" });
  const active = useRef<AbortController | null>(null);
  const refresh = useCallback(() => {
    active.current?.abort();
    const request = new AbortController();
    active.current = request;
    setResult({ kind: "loading" });
    void readSharedProject(id, owner, request.signal).then(
      (summary) => {
        if (!request.signal.aborted) setResult({ kind: "ready", summary });
      },
      (error: unknown) => {
        if (request.signal.aborted) return;
        if (needsShareSession(error)) {
          setResult({ kind: "unavailable" });
          recheck();
          return;
        }
        setResult({
          kind: error instanceof ApiError && error.status === 404 ? "unavailable" : "error",
        });
      }
    );
  }, [id, owner, recheck]);

  useEffect(() => {
    refresh();
    window.addEventListener("focus", refresh);
    return () => {
      active.current?.abort();
      window.removeEventListener("focus", refresh);
    };
  }, [refresh]);

  if (result.kind === "ready") {
    const { title, description, status, start, end } = result.summary;
    return (
      <>
        <h1>{title}</h1>
        {description && <p>{description}</p>}
        <dl className="detail-fields">
          <div>
            <dt>Status</dt>
            <dd>{statuses[status]}</dd>
          </div>
          {start && (
            <div>
              <dt>Start Date</dt>
              <dd>
                <time dateTime={start}>{start}</time>
              </dd>
            </div>
          )}
          {end && (
            <div>
              <dt>End Date</dt>
              <dd>
                <time dateTime={end}>{end}</time>
              </dd>
            </div>
          )}
        </dl>
        <button type="button" className="control" onClick={refresh}>
          Refresh Summary
        </button>
      </>
    );
  }

  return (
    <>
      <h1>Shared Project Summary</h1>
      {result.kind === "loading" && <p role="status">Loading summary…</p>}
      {result.kind === "unavailable" && <p role="alert">This shared project is unavailable.</p>}
      {result.kind === "error" && (
        <>
          <p role="alert">Couldn’t load the project summary.</p>
          <button type="button" className="control" onClick={refresh}>
            Retry
          </button>
        </>
      )}
    </>
  );
}
