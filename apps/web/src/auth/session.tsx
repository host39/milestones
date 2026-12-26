import { AuthError, current, logout } from "@web/auth/api";
import { messages } from "@web/auth/messages";
import { discardExportKey } from "@web/auth/password";
import { SignIn } from "@web/auth/sign-in";
import { PageTitle } from "@web/components/Layout/PageTitle";
import { DefaultLoading } from "@web/components/Suspense/DefaultLoading";
import { forget, lock } from "@web/encryption/client";
import { Gate } from "@web/encryption/gate";
import { clearEncryptedCache, endSession } from "@web/encryption/storage";
import type { PlanningConnection } from "@web/planning/data";
import { claimHome, type HomeLease, observeHomeEpoch, purgeHome } from "@web/planning/home-cache";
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
  denied: boolean,
  background: boolean
): State {
  if (!denied && (background || (state.kind === "account" && connection.phase !== "verified")))
    return state;
  return { kind: "error", message: sessionError(error) };
}

export function Session() {
  const [state, setState] = useState<State>({ kind: "loading" });
  const [leaving, setLeaving] = useState(false);
  const [error, setError] = useState(false);
  const [cached, setCached] = useState(false);
  const [cleanupFailed, setCleanupFailed] = useState(false);
  const [workspaceDenied, setWorkspaceDenied] = useState(false);
  const verifiedOwner = useRef<string | undefined>(undefined);
  const channel = useRef<BroadcastChannel | null>(null);
  const revision = useRef(0);
  const [lease, setLease] = useState<HomeLease>();
  const activeLease = useRef(lease);
  const changeLease = useCallback((next?: HomeLease) => {
    activeLease.current = next;
    setLease(next);
  }, []);
  const clearHome = useCallback(() => {
    lock();
    changeLease();
    void purgeHome();
  }, [changeLease]);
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
      checking: PlanningConnection,
      epoch: string | undefined
    ) => {
      if (!result || version !== revision.current) return;
      setState(sessionState(result, confirm));
      if (result.kind !== "account") return;
      if (checking.phase === "checking" && checking === getConnection())
        changeConnection("verified");
      const { id, pending, disabled } = result.user;
      const previous = verifiedOwner.current;
      verifiedOwner.current = id;
      setCached(false);
      if (previous && previous !== id) {
        lock();
        void endSession().catch(() => setCleanupFailed(true));
      }
      if (pending || disabled) {
        discardExportKey();
        void endSession().catch(() => setCleanupFailed(true));
        return clearHome();
      }
      if (activeLease.current?.owner === id) return;
      changeLease();
      void claimHome(epoch, id).then((next) => {
        if (version === revision.current) changeLease(next);
      });
    },
    [changeConnection, changeLease, clearHome, getConnection]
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
      async function onDenial() {
        if (version !== revision.current) return false;
        denied = true;
        clearHome();
        discardExportKey();
        setState({ kind: "loading" });
        const owner = verifiedOwner.current;
        verifiedOwner.current = undefined;
        if (owner) channel.current?.postMessage("expired");
        try {
          const retained = await endSession();
          if (version === revision.current) setCached(retained);
        } catch {
          setCleanupFailed(true);
        }
        return version === revision.current;
      }
      try {
        const epoch = activeLease.current?.epoch ?? (await observeHomeEpoch());
        if (version !== revision.current) return;
        const result = await current(onDenial);
        acceptVerification(result, version, confirm, checking, epoch);
      } catch (error) {
        if (version !== revision.current) return;
        const connection = getConnection();
        setState((previous) => failedSession(previous, error, connection, denied, background));
      } finally {
        if (foreground.current === version) foreground.current = undefined;
      }
    },
    [acceptVerification, clearHome, getConnection]
  );
  const recheck = useCallback(() => {
    clearHome();
    setWorkspaceDenied(false);
    setState({ kind: "loading" });
    void refresh();
  }, [clearHome, refresh]);
  const recheckWorkspace = useCallback(() => {
    recheck();
    setWorkspaceDenied(true);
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
      clearHome();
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
  }, [changeConnection, clearHome, recheck, refresh]);

  useEffect(() => {
    if (state.kind !== "account" || leaving) return;
    const focus = () => void refresh();
    window.addEventListener("focus", focus);
    return () => window.removeEventListener("focus", focus);
  }, [state.kind, leaving, refresh]);

  function changed(action: "login" | "logout") {
    channel.current?.postMessage("changed");
    setWorkspaceDenied(false);
    setState({ kind: "loading" });
    void refresh({ confirm: action === "login" });
  }

  async function signOut() {
    const owner = state.kind === "account" ? state.user.id : undefined;
    revision.current++;
    clearHome();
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
    const { id, displayName, username, email } = state.user;
    if (workspaceDenied)
      return (
        <main className="auth">
          <div className="auth-panel">
            {warning}
            <p role="alert">Couldn’t load your workspace.</p>
            <button type="button" className="control" onClick={() => setWorkspaceDenied(false)}>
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
          {(encrypted) => (
            <Planning
              key={String(encrypted)}
              encrypted={encrypted}
              account={{ id, displayName, username, email }}
              connection={connection}
              getConnection={getConnection}
              signOut={signOut}
              logoutFailed={error}
              lease={!encrypted && lease?.owner === id ? lease : undefined}
              recheck={recheckWorkspace}
              recheckStream={recheckStream}
            />
          )}
        </Gate>
      </>
    );
  }

  if (state.kind === "loading" || leaving) return <DefaultLoading label={messages.checking} />;

  return (
    <main className="auth">
      <div className="auth-panel">
        <div className="wordmark">
          <img src={logo} alt="" />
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
