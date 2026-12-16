import { AuthError, current, logout } from "@web/auth/api";
import { messages } from "@web/auth/messages";
import { SignIn } from "@web/auth/sign-in";
import { PageTitle } from "@web/components/Layout/PageTitle";
import { LogOut } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";

const logo = new URL("../../../../docs/brand/logo/svg/milestones-icon.svg", import.meta.url).href;
type State =
  Awaited<ReturnType<typeof current>> | { kind: "loading" } | { kind: "error"; message: string };

export function Session() {
  const [state, setState] = useState<State>({ kind: "loading" });
  const [leaving, setLeaving] = useState(false);
  const [error, setError] = useState(false);
  const channel = useRef<BroadcastChannel | null>(null);
  const revision = useRef(0);

  const refresh = useCallback(async (confirm = false) => {
    const version = ++revision.current;
    setError(false);
    try {
      const result = await current();
      if (version !== revision.current) return;
      setState(
        confirm && result.kind === "guest"
          ? { kind: "error", message: messages.unconfirmed }
          : result
      );
    } catch (error) {
      if (version !== revision.current) return;
      const message =
        error instanceof AuthError && error.status === 429 ? error.message : messages.unavailable;
      setState({ kind: "error", message });
    }
  }, []);

  useEffect(() => {
    const events = new BroadcastChannel("milestones.session");
    channel.current = events;
    events.onmessage = () => void refresh();
    const restore = (event: PageTransitionEvent) => {
      if (event.persisted) void refresh();
    };
    window.addEventListener("pageshow", restore);
    void refresh();
    return () => {
      revision.current++;
      window.removeEventListener("pageshow", restore);
      events.close();
      channel.current = null;
    };
  }, [refresh]);

  useEffect(() => {
    if (state.kind !== "account" || leaving) return;
    const focus = () => void refresh();
    window.addEventListener("focus", focus);
    return () => window.removeEventListener("focus", focus);
  }, [state.kind, leaving, refresh]);

  function changed(action: "login" | "logout") {
    channel.current?.postMessage("changed");
    setState({ kind: "loading" });
    void refresh(action === "login");
  }

  async function signOut() {
    revision.current++;
    setLeaving(true);
    setError(false);
    try {
      await logout();
      changed("logout");
    } catch {
      setError(true);
    } finally {
      setLeaving(false);
    }
  }

  return (
    <main className="auth">
      <div className="auth-panel">
        <div className="wordmark">
          <img src={logo} alt="" />
          Milestones
        </div>
        {state.kind === "loading" && <p role="status">{messages.checking}</p>}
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
        {state.kind === "account" && (
          <>
            <PageTitle page={messages.account} />
            <div>
              <p>{messages.signedIn}</p>
              <h1>{state.user.displayName}</h1>
              <p>@{state.user.username}</p>
            </div>
            {state.user.disabled ? (
              <p>{messages.disabled}</p>
            ) : (
              state.user.pending && <p>{messages.pending}</p>
            )}
            {error && <p role="alert">{messages.logoutFailed}</p>}
            <button type="button" className="control" disabled={leaving} onClick={signOut}>
              <LogOut size={16} aria-hidden />
              {messages.signOut}
            </button>
          </>
        )}
      </div>
    </main>
  );
}
