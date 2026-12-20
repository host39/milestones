import { listSharedProjects, needsShareSession, sharedProjectPath } from "@web/api/sharing";
import { useEffect, useState } from "react";
import { Link } from "react-router-dom";

const pageSize = 20;

type Access = { owner: string; expire: () => void };

export function SharedProjectList({ ready, ...access }: Access & { ready: boolean }) {
  const [open, setOpen] = useState(false);
  return (
    <details className="view-summary" onToggle={(event) => setOpen(event.currentTarget.open)}>
      <summary>Shared With Me</summary>
      {open && (ready ? <SharedPage {...access} /> : <p>Reconnect to view shared projects.</p>)}
    </details>
  );
}

function SharedPage({ owner, expire }: Access) {
  const [offset, setOffset] = useState(0);
  const [result, setResult] = useState<Awaited<ReturnType<typeof listSharedProjects>> | "failed">();
  useEffect(() => {
    let active: AbortController | undefined;
    function refresh() {
      active?.abort();
      const request = new AbortController();
      active = request;
      setResult(undefined);
      void listSharedProjects(owner, pageSize, offset, request.signal).then(
        (page) => {
          if (!request.signal.aborted) setResult(page);
        },
        (error: unknown) => {
          if (request.signal.aborted) return;
          if (needsShareSession(error)) expire();
          else setResult("failed");
        }
      );
    }
    refresh();
    window.addEventListener("focus", refresh);
    return () => {
      active?.abort();
      window.removeEventListener("focus", refresh);
    };
  }, [owner, offset, expire]);

  if (!result) return <p role="status">Loading shared projects…</p>;
  if (result === "failed") return <p role="alert">Couldn’t load shared projects.</p>;
  return (
    <>
      {result.items.length ? (
        <ul className="project-list">
          {result.items.map((item) => (
            <li key={item.id}>
              <Link className="project-card" to={sharedProjectPath(item.id)}>
                {item.title}
              </Link>
            </li>
          ))}
        </ul>
      ) : (
        <p>No shared projects on this page.</p>
      )}
      {(offset > 0 || result.total > offset + pageSize) && (
        <div className="form-actions">
          <button
            type="button"
            className="control"
            disabled={offset === 0}
            onClick={() => setOffset(offset - pageSize)}
          >
            Previous
          </button>
          <button
            type="button"
            className="control"
            disabled={result.total <= offset + pageSize}
            onClick={() => setOffset(offset + pageSize)}
          >
            Next
          </button>
        </div>
      )}
    </>
  );
}
