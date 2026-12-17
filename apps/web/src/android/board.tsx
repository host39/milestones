import {
  type Account,
  code,
  moveCard,
  needsSession,
  type SavedBoard,
  type Task,
} from "@web/android/api";
import { ConnectionStatus } from "@web/planning/connection";
import { taskStatus } from "@web/planning/lists";
import { taskPlacement } from "@web/planning/task-order";
import { Board } from "@web/workspace/board";
import { formatDate, type Status } from "@web/workspace/model";
import { useEffect, useLayoutEffect, useRef, useState } from "react";

const lanes = {
  Todo: "todo",
  "In Progress": "inProgress",
  Done: "done",
} satisfies Record<Status, Task["status"]>;

// The owner-keyed reader stays mounted while a foreground check hides the Board.
export function useBoardMove(
  account: Account,
  recheck: () => void,
  reload: (revision: string, notice?: string) => void
) {
  const pending = useRef(false);
  const [moving, setMoving] = useState(false);
  useLayoutEffect(
    () => () => {
      pending.current = false;
    },
    []
  );

  function failed(error: unknown, revision: string) {
    if (!pending.current) return;
    if (needsSession(error)) return recheck();
    reload(
      revision,
      ["CONFLICT", "MISSING"].includes(code(error) ?? "")
        ? "The Board changed. Review the current order."
        : "Couldn’t confirm the move. Check the order before trying again."
    );
  }

  async function move(
    { board, task }: { board: SavedBoard; task: Task },
    lane: Status,
    before?: string
  ) {
    if (pending.current || !navigator.onLine || document.hidden) return;
    const status = lanes[lane];
    const placement = taskPlacement(
      board.items.filter((row) => row.status === status),
      task.id,
      before
    );
    if (placement === null) return reload(board.view.revision);
    if (!placement) return;
    pending.current = true;
    setMoving(true);
    try {
      const revision = await moveCard(account, board.view, task, placement, status);
      if (pending.current) reload(revision);
    } catch (error) {
      failed(error, board.view.revision);
    } finally {
      pending.current = false;
      setMoving(false);
    }
  }

  return { moving, move };
}

type Props = {
  board: SavedBoard;
  busy: boolean;
  move: ReturnType<typeof useBoardMove>["move"];
};

export function StatusBoard({ board, busy, move }: Props) {
  const [online, setOnline] = useState(navigator.onLine);
  useEffect(() => {
    const update = () => setOnline(navigator.onLine);
    window.addEventListener("offline", update);
    window.addEventListener("online", update);
    return () => {
      window.removeEventListener("offline", update);
      window.removeEventListener("online", update);
    };
  }, []);

  const items = board.items.map((task) => ({
    ...task,
    status: taskStatus[task.status],
    task,
    board,
  }));
  return (
    <>
      <h2>{board.view.title}</h2>
      {!online && <ConnectionStatus availability={{ status: "offline" }} />}
      <Board
        items={items}
        busy={busy || !online}
        laneLimit={(lane) => ({
          status: board.limits.find(
            ({ lane: limit }) => limit.kind === "status" && limit.status === lanes[lane]
          ),
        })}
        move={(item, lane, { before }) => {
          if (!busy && item.board === board) return move(item, lane, before);
        }}
        card={({ task }, drag) => (
          <article className="task-card" {...drag}>
            <strong>{task.title}</strong>
            {task.end && <small>{formatDate(task.end)}</small>}
          </article>
        )}
      />
    </>
  );
}
