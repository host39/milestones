import type { HabitsConnection, HabitsSession } from "@web/api/habits";
import {
  createContext,
  type ReactNode,
  use,
  useCallback,
  useEffect,
  useRef,
  useState,
} from "react";

type Peer = {
  connection: HabitsConnection;
  session: HabitsSession;
};

const HabitsContext = createContext<{
  peer?: Peer;
  connect: (peer: Peer) => void;
  disconnect: (issued?: HabitsSession) => void;
} | null>(null);

// The authenticated Planning tree is keyed by its Milestones account.
export function HabitsProvider({ children }: { children: ReactNode }) {
  const active = useRef<Peer | undefined>(undefined);
  const [peer, setPeer] = useState<Peer>();
  useEffect(() => () => active.current?.session.close(), []);

  const connect = useCallback((next: Peer) => {
    active.current?.session.close();
    active.current = next;
    setPeer(next);
  }, []);

  const disconnect = useCallback((issued?: HabitsSession) => {
    if (issued && issued !== active.current?.session) return;
    active.current?.session.close();
    active.current = undefined;
    setPeer(undefined);
  }, []);

  return <HabitsContext value={{ peer, connect, disconnect }}>{children}</HabitsContext>;
}

export function useHabitsSession(connection: HabitsConnection | null | undefined) {
  const context = use(HabitsContext);
  if (!context) throw new Error("Missing Habits provider");
  const { peer, connect, disconnect } = context;
  const session =
    connection &&
    peer?.connection.apiOrigin === connection.apiOrigin &&
    peer.connection.webOrigin === connection.webOrigin
      ? peer.session
      : undefined;
  return { session, connect, disconnect };
}
