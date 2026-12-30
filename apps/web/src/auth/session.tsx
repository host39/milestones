import { AuthError, current, logout } from "@web/auth/api";
import { rememberEmailDevice } from "@web/auth/email-device";
import { messages } from "@web/auth/messages";
import { discardExportKey } from "@web/auth/password";
import { SignIn } from "@web/auth/sign-in";
import { PageTitle } from "@web/components/Layout/PageTitle";
import { DefaultLoading } from "@web/components/Suspense/DefaultLoading";
import { forget, lock } from "@web/encryption/client";
import { Gate } from "@web/encryption/gate";
import {
  clearEncryptedCache,
  endSession,
  rememberVerifiedSession,
  verifiedSessionOwner,
} from "@web/encryption/storage";
import type { PlanningConnection } from "@web/planning/data";
import { LogOut } from "lucide-react";
import { lazy, useCallback, useEffect, useRef, useState } from "react";
import { flushSync } from "react-dom";

const Planning = lazy(() => import("@web/planning/page"));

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
  denied: boolean,
  background: boolean
): State {
  if (!denied && (background || (state.kind === "account" && connection.phase !== "verified")))
    return state;
  return { kind: "error", message: sessionError(error) };
}

// RSAuth now keeps keys in rsauth-kept. The Milestones record and history stores stay in place.
function discardRetiredCaches() {
  for (const name of ["milestones-home", "rsauth"]) {
    try {
      indexedDB.deleteDatabase(name);
    } catch {
      // Browsers can deny storage. Session checks must still run.
    }
  }
}

function closeWorkspace() {
  lock();
  discardRetiredCaches();
}

export function Session() {
  const [state, setState] = useState<State>({ kind: "loading" });
  const [leaving, setLeaving] = useState(false);
  const [error, setError] = useState(false);
  const [cached, setCached] = useState(false);
  const [cleanupFailed, setCleanupFailed] = useState(false);
  const [deniedOwner, setDeniedOwner] = useState<string>();
  const account =
    state.kind === "account" && !state.user.pending && !state.user.disabled
      ? state.user
      : undefined;
  const ownerId = account?.id;
  const email = account?.email;
  useEffect(() => {
    if (ownerId && email) void rememberEmailDevice(ownerId, email);
  }, [ownerId, email]);
  const verifiedOwner = useRef<string | undefined>(undefined);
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
    async (
      result: Awaited<ReturnType<typeof current>>,
      version: number,
      confirm: boolean,
      checking: PlanningConnection
    ) => {
      if (!result || version !== revision.current) return;
      if (result.kind !== "account") {
        setState(sessionState(result, confirm));
        return;
      }
      const { id, pending, disabled } = result.user;
      await rememberVerifiedSession(id).catch(() => setCleanupFailed(true));
      if (version !== revision.current) return;
      setState(result);
      if (checking.phase === "checking" && checking === getConnection())
        changeConnection("verified");
      const previous = verifiedOwner.current;
      verifiedOwner.current = id;
      setCached(false);
      if (previous !== id) {
        setDeniedOwner(undefined);
        closeWorkspace();
      }
      if (pending || disabled) {
        discardExportKey();
        void endSession(id).catch(() => setCleanupFailed(true));
        closeWorkspace();
      }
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
      const ownerAtCheck =
        verifiedOwner.current ??
        verifiedSessionOwner().catch(() => {
          setCleanupFailed(true);
          return undefined;
        });
      async function onDenial() {
        if (version !== revision.current) return false;
        denied = true;
        closeWorkspace();
        discardExportKey();
        setState({ kind: "loading" });
        verifiedOwner.current = undefined;
        try {
          const owner = await ownerAtCheck;
          if (version !== revision.current) return false;
          if (owner) channel.current?.postMessage("expired");
          const retained = await endSession(owner);
          if (version === revision.current) setCached(retained);
        } catch {
          setCleanupFailed(true);
        }
        return version === revision.current;
      }
      try {
        const result = await current(onDenial);
        await acceptVerification(result, version, confirm, checking);
      } catch (error) {
        if (version !== revision.current) return;
        const connection = getConnection();
        setState((previous) => failedSession(previous, error, connection, denied, background));
      } finally {
        if (foreground.current === version) foreground.current = undefined;
      }
    },
    [acceptVerification, getConnection]
  );
  const recheck = useCallback(
    (owner?: string) => {
      closeWorkspace();
      setDeniedOwner(owner);
      setState({ kind: "loading" });
      void refresh();
    },
    [refresh]
  );
  const recheckWorkspace = useCallback(() => {
    recheck(verifiedOwner.current);
  }, [recheck]);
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
    discardRetiredCaches();
    const events = new BroadcastChannel("milestones.session");
    channel.current = events;
    events.onmessage = ({ data }) => {
      if (data === "expired") {
        verifiedOwner.current = undefined;
        discardExportKey();
      }
      recheck();
    };
    function freeze(event: PageTransitionEvent) {
      if (!event.persisted) return;
      frozen.current = true;
      closeWorkspace();
      revision.current++;
      // The browser may capture the current DOM before a React update can paint.
      flushSync(() => setState({ kind: "loading" }));
    }
    function restore(event: PageTransitionEvent) {
      if (!event.persisted) return;
      frozen.current = false;
      changeConnection(navigator.onLine ? "checking" : "offline");
      void refresh();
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
  }, [changeConnection, recheck, refresh]);

  useEffect(() => {
    if (state.kind !== "account" || leaving) return;
    const focus = () => void refresh();
    window.addEventListener("focus", focus);
    return () => window.removeEventListener("focus", focus);
  }, [state.kind, leaving, refresh]);

  function changed(action: "login" | "logout") {
    channel.current?.postMessage("changed");
    setDeniedOwner(undefined);
    setState({ kind: "loading" });
    void refresh({ confirm: action === "login" });
  }

  async function signOut() {
    const owner = state.kind === "account" ? state.user.id : undefined;
    revision.current++;
    closeWorkspace();
    discardExportKey();
    verifiedOwner.current = undefined;
    setLeaving(true);
    setError(false);
    try {
      if (!(await forget(owner))) setCleanupFailed(true);
      channel.current?.postMessage("expired");
      await logout();
      changed("logout");
    } catch {
      await refresh();
      setError(true);
    } finally {
      setLeaving(false);
    }
  }

  const warning = cleanupFailed && (
    <p role="alert">
      Couldn’t clear local encryption data. Clear site data in your browser settings.
    </p>
  );
  if (state.kind === "account" && !state.user.pending && !state.user.disabled && !leaving) {
    const { id, displayName, username, email, role } = state.user;
    if (deniedOwner === id)
      return (
        <main className="auth">
          <div className="auth-panel">
            {warning}
            <p role="alert">Couldn’t load your workspace.</p>
            <button type="button" className="control" onClick={() => setDeniedOwner(undefined)}>
              {messages.retry}
            </button>
            <button type="button" className="control" onClick={() => void signOut()}>
              {messages.signOut}
            </button>
          </div>
        </main>
      );
    return (
      <>
        {warning}
        <Gate
          key={id}
          account={{ id, name: displayName, username }}
          signOut={() => void signOut()}
          recheck={recheck}
          logoutFailed={error}
        >
          <Planning
            account={{ id, displayName, username, email, role }}
            connection={connection}
            getConnection={getConnection}
            signOut={signOut}
            logoutFailed={error}
            recheck={recheckWorkspace}
            recheckStream={recheckStream}
          />
        </Gate>
      </>
    );
  }

  if (state.kind === "loading" || leaving) return <DefaultLoading label={messages.checking} />;

  return (
    <main className="auth">
      <div className="auth-panel">
        <div className="wordmark">
          <span className="logo" aria-hidden />
          Milestones
        </div>
        {warning}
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
        {cached && state.kind !== "account" && (
          <div>
            <p>
              Keep encrypted records for faster sign-in, or clear them for all accounts in this
              browser.
            </p>
            <button
              type="button"
              className="control"
              onClick={() => {
                void clearEncryptedCache().then(
                  () => setCached(false),
                  () => setCleanupFailed(true)
                );
              }}
            >
              Clear Encrypted Cache
            </button>
          </div>
        )}
        {state.kind === "account" && (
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
