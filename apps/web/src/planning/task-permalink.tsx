import { ApiError } from "@web/api/errors";
import { lookupTask } from "@web/api/planning";
import { type PlanningConnection, unauthorized } from "@web/planning/data";
import type { TaskEdit } from "@web/planning/task-editor";
import { useCallback, useEffect, useRef, useState } from "react";
import { Link } from "react-router-dom";

type Props = {
  taskId: string;
  owner: string;
  connection: PlanningConnection;
  getConnection: () => PlanningConnection;
  open: (edit: TaskEdit) => void;
  expire: () => void;
};

export function TaskPermalink({ taskId, owner, connection, getConnection, open, expire }: Props) {
  const reading = useRef<AbortController>(null);
  const [status, setStatus] = useState<"loading" | "failed" | "ready">("loading");
  const reload = useCallback(() => {
    if (connection.phase !== "verified") return;
    reading.current?.abort();
    const request = new AbortController();
    reading.current = request;
    const active = () => !request.signal.aborted && getConnection() === connection;
    setStatus("loading");
    void lookupTask(taskId, owner, request.signal).then(
      (initial) => {
        if (!active()) return;
        setStatus("ready");
        open({ initial });
      },
      (error: unknown) => {
        if (!active()) return;
        if (unauthorized(error) || (error instanceof ApiError && error.status === 412)) expire();
        else setStatus("failed");
      }
    );
  }, [connection, expire, getConnection, open, owner, taskId]);

  useEffect(() => {
    reload();
    return () => reading.current?.abort();
  }, [reload]);

  if (connection.phase !== "verified" || status === "ready") return null;
  if (status === "loading") return <p role="status">Opening task…</p>;
  return (
    <div role="alert">
      <p>Couldn’t open this task.</p>
      <button type="button" className="control" onClick={reload}>
        Retry
      </button>
      <Link to="/" className="text-button">
        Go Home
      </Link>
    </div>
  );
}
