import { client, ready } from "@serenity-kit/opaque";

export type Command =
  | { kind: "login" | "register"; password: string }
  | { kind: "finish"; response: string }
  | { kind: "rekey" };

export type Reply =
  | { kind: "message"; value: string; exportKey?: string; sessionKey?: string }
  | { kind: "invalid" | "failed" };

// Each operation has a dedicated worker. The export key unlocks vault slots and the sign-in
// session key proves the server.
let password: string;
let keys: { exportKey?: string; sessionKey?: string } = {};
let finish: ((response: string) => string | undefined) | undefined;

async function handle(command: Command) {
  await ready;
  if (command.kind === "finish") {
    keys = {};
    const value = finish?.(command.response);
    finish = undefined;
    return value;
  }
  if (command.kind !== "rekey") password = command.password;
  if (command.kind === "login") {
    const { clientLoginState, startLoginRequest } = client.startLogin({ password });
    finish = (loginResponse) => {
      const result = client.finishLogin({ password, clientLoginState, loginResponse });
      keys = { exportKey: result?.exportKey, sessionKey: result?.sessionKey };
      return result?.finishLoginRequest;
    };
    return startLoginRequest;
  }
  const { clientRegistrationState, registrationRequest } = client.startRegistration({ password });
  finish = (registrationResponse) => {
    const result = client.finishRegistration({
      password,
      clientRegistrationState,
      registrationResponse,
    });
    keys = { exportKey: result.exportKey };
    return result.registrationRecord;
  };
  return registrationRequest;
}

globalThis.addEventListener("message", async (event: MessageEvent<Command>) => {
  try {
    const value = await handle(event.data);
    globalThis.postMessage(
      (value ? { kind: "message", value, ...keys } : { kind: "invalid" }) satisfies Reply
    );
  } catch {
    globalThis.postMessage({ kind: "failed" } satisfies Reply);
  }
});
