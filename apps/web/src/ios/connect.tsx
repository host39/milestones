import { messages } from "@web/auth/messages";
import { PageTitle } from "@web/components/Layout/PageTitle";
import { Wordmark } from "@web/components/Layout/Wordmark";
import { type SubmitEvent, useCallback, useEffect, useState } from "react";
import { z } from "zod";

type Native = {
  __TAURI__: {
    core: { invoke: (command: "server" | "connect", args?: object) => Promise<unknown> };
  };
};

const { invoke } = (globalThis as typeof globalThis & Native).__TAURI__.core;

/** The app replaces this page once the server answers, and says nothing when it does not. */
const patience = 15_000;

type State =
  { kind: "starting" } | { kind: "connecting"; server: string } | { kind: "asking"; error: string };

/** The origin of what the person typed, with or without `https://`. */
function originOf(address: string) {
  const text = address.trim();
  try {
    const url = new URL(text.includes("://") ? text : `https://${text}`);
    return url.protocol === "https:" && url.hostname ? url.origin : undefined;
  } catch {
    return undefined;
  }
}

export default function Connect() {
  const [state, setState] = useState<State>({ kind: "starting" });
  const [address, setAddress] = useState("");

  const connect = useCallback(async (server: string) => {
    setState({ kind: "connecting", server });
    try {
      await invoke("connect", { address: server });
    } catch {
      setState({ kind: "asking", error: "Couldn’t open the server. Try again." });
    }
  }, []);

  useEffect(() => {
    // Only the app's own link asks to choose. Every other start opens the last server.
    const choosing = new URLSearchParams(globalThis.location.search).has("choose");
    void invoke("server")
      .then((saved) => z.string().nullable().parse(saved))
      .catch(() => null)
      .then((saved) => {
        setAddress(saved ?? "");
        if (saved && !choosing) return connect(saved);
        setState({ kind: "asking", error: "" });
      });
  }, [connect]);

  useEffect(() => {
    if (state.kind !== "connecting") return;
    const { server } = state;
    const timer = window.setTimeout(
      () =>
        setState({
          kind: "asking",
          error: `${server} doesn’t answer. Check the address and your connection. If iOS asked whether Milestones may find devices on your local network, allow it for a server at home.`,
        }),
      patience
    );
    return () => window.clearTimeout(timer);
  }, [state]);

  function submit(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault();
    const server = originOf(address);
    if (server) void connect(server);
    else setState({ kind: "asking", error: "Enter an HTTPS address." });
  }

  const title = "Connect to Server";
  return (
    <main className="auth">
      <PageTitle page={title} />
      <div className="auth-panel">
        <Wordmark />
        {state.kind === "asking" ? (
          <>
            <h1>{title}</h1>
            {state.error && <p role="alert">{state.error}</p>}
            <form onSubmit={submit}>
              <fieldset>
                <label>
                  Server URL
                  <input
                    name="origin"
                    inputMode="url"
                    autoCapitalize="none"
                    autoCorrect="off"
                    spellCheck={false}
                    placeholder="https://milestones.example.com"
                    value={address}
                    onChange={(event) => setAddress(event.target.value)}
                    required
                  />
                </label>
                <button type="submit" className="primary">
                  Connect
                </button>
              </fieldset>
            </form>
          </>
        ) : (
          <p role="status">
            {state.kind === "connecting" ? `Opening ${state.server}…` : messages.working}
          </p>
        )}
      </div>
    </main>
  );
}
