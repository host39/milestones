import { AuthError, current, logout } from "@web/auth/api";
import { messages } from "@web/auth/messages";
import { SignIn } from "@web/auth/sign-in";
import { PageTitle } from "@web/components/Layout/PageTitle";
import type { PlanningConnection } from "@web/planning/data";
import { LogOut } from "lucide-react";
import { lazy, useCallback, useEffect, useRef, useState } from "react";
import { flushSync } from "react-dom";

const Planning = lazy(() => import("@web/planning/page"));

const logo = new URL("../../../../docs/brand/logo/svg/milestones-icon.svg", import.meta.url).href;
type Verified = NonNullable<Awaited<ReturnType<typeof current>>>;
type State = Verified | { kind: "loading" } | { kind: "error"; message: string };

function sessionError(error: unknown) {
  return error instanceof AuthError && error.status === 429 ? error.message : messages.unavailable;
}

function sessionState(result: Verified, confirm: boolean): State {
  return confirm && result.kind === "guest"
    ? { kind: "error", message: messages.unconfirmed }
    : result;
}

function failedSession(
  state: State,
  error: unknown,
  connection: PlanningConnection,
  denied: boolean
): State {
  if (!denied && state.kind === "account" && connection.phase !== "verified") return state;
  return { kind: "error", message: sessionError(error) };
}

export function Session() {
  const [state, setState] = useState<State>({ kind: "loading" });
  const [leaving, setLeaving] = useState(false);
  const [error, setError] = useState(false);
  const channel = useRef<BroadcastChannel | null>(null);
  const revision = useRef(0);
  const foreground = useRef<number | undefined>(undefined);
  const frozen = useRef(false);
  const [connection, setConnection] = useState<PlanningConnection>(() => ({
    phase: navigator.onLine ? "verified" : "offline",
  }));
  const connectionRef = useRef(connection);
  const getConnection = useCallback(() => connectionRef.current, []);
  const changeConnection = useCallback((phase: PlanningConnection["phase"]) => {
    const next = { phase };
    connectionRef.current = next;
    setConnection(next);
  }, []);

  const acceptVerification = useCallback(
    (
      result: Awaited<ReturnType<typeof current>>,
      version: number,
      confirm: boolean,
      checking: PlanningConnection
    ) => {
      if (!result || version !== revision.current) return;
      setState(sessionState(result, confirm));
      if (
        result.kind === "account" &&
        checking.phase === "checking" &&
        checking === getConnection()
      )
        changeConnection("verified");
    },
    [changeConnection, getConnection]
  );

  const refresh = useCallback(
    async ({ confirm = false, background = false } = {}) => {
      if (frozen.current) return;
      const version = ++revision.current;
      const checking = getConnection();
      if (!background) {
        foreground.current = version;
        setError(false);
      }
      let denied = false;
      try {
        const result = await current(() => {
          if (version !== revision.current) return false;
          denied = true;
          setState({ kind: "loading" });
          return true;
        });
        acceptVerification(result, version, confirm, checking);
      } catch (error) {
        if (version !== revision.current || (background && !denied)) return;
        const connection = getConnection();
        setState((previous) => failedSession(previous, error, connection, denied));
      } finally {
        if (foreground.current === version) foreground.current = undefined;
      }
    },
    [acceptVerification, getConnection]
  );
  const recheckStream = useCallback(() => {
    if (foreground.current === undefined) void refresh({ background: true });
  }, [refresh]);

  useEffect(() => {
    const offline = () => changeConnection("offline");
    function online() {
      changeConnection("checking");
      void refresh();
    }
    window.addEventListener("offline", offline);
    window.addEventListener("online", online);
    return () => {
      window.removeEventListener("offline", offline);
      window.removeEventListener("online", online);
    };
  }, [changeConnection, refresh]);

  useEffect(() => {
    const events = new BroadcastChannel("milestones.session");
    channel.current = events;
    function recheck() {
      setState({ kind: "loading" });
      void refresh();
    }
    events.onmessage = recheck;
    function freeze(event: PageTransitionEvent) {
      if (!event.persisted) return;
      frozen.current = true;
      revision.current++;
      // The browser may capture the current DOM before a React update can paint.
      flushSync(() => setState({ kind: "loading" }));
    }
    function restore(event: PageTransitionEvent) {
      if (!event.persisted) return;
      frozen.current = false;
      changeConnection(navigator.onLine ? "checking" : "offline");
      recheck();
    }
    window.addEventListener("pagehide", freeze);
    window.addEventListener("pageshow", restore);
    void refresh();
    return () => {
      revision.current++;
      window.removeEventListener("pagehide", freeze);
      window.removeEventListener("pageshow", restore);
      events.close();
      channel.current = null;
    };
  }, [changeConnection, refresh]);

  useEffect(() => {
    if (state.kind !== "account" || leaving) return;
    const focus = () => void refresh();
    window.addEventListener("focus", focus);
    return () => window.removeEventListener("focus", focus);
  }, [state.kind, leaving, refresh]);

  function changed(action: "login" | "logout") {
    channel.current?.postMessage("changed");
    setState({ kind: "loading" });
    void refresh({ confirm: action === "login" });
  }

  async function signOut() {
    revision.current++;
    setLeaving(true);
    setError(false);
    try {
      await logout();
      changed("logout");
    } catch {
      await refresh();
      setError(true);
    } finally {
      setLeaving(false);
    }
  }

  if (state.kind === "account" && !state.user.pending && !state.user.disabled && !leaving) {
    return (
      <Planning
        key={state.user.id}
        connection={connection}
        getConnection={getConnection}
        name={state.user.displayName}
        signOut={signOut}
        logoutFailed={error}
        recheck={refresh}
        recheckStream={recheckStream}
      />
    );
  }

  return (
    <main className="auth">
      <div className="auth-panel">
        <div className="wordmark">
          <img src={logo} alt="" />
          Milestones
        </div>
        {(state.kind === "loading" || leaving) && <p role="status">{messages.checking}</p>}
        {state.kind === "error" && (
          <>
            <p role="alert">{state.message}</p>
            <button
              type="button"
              className="control"
              onClick={() => {
                setState({ kind: "loading" });
                void refresh();
              }}
            >
              {messages.retry}
            </button>
          </>
        )}
        {state.kind === "guest" && (
          <SignIn setup={state.setup} onSignedIn={() => changed("login")} />
        )}
        {state.kind === "account" && !leaving && (
          <>
            <PageTitle page={messages.account} />
            <div>
              <p>{messages.signedIn}</p>
              <h1>{state.user.displayName}</h1>
              <p>@{state.user.username}</p>
            </div>
            <p>{state.user.disabled ? messages.disabled : messages.pending}</p>
            {error && <p role="alert">{messages.logoutFailed}</p>}
            <button type="button" className="control" onClick={signOut}>
              <LogOut size={16} aria-hidden />
              {messages.signOut}
            </button>
          </>
        )}
      </div>
    </main>
  );
}
