import { client, ready } from "@serenity-kit/opaque";

export type Command =
  | { kind: "login" | "register"; password: string }
  | { kind: "finish"; response: string }
  | { kind: "rekey" };

export type Reply =
  { kind: "message"; value: string; exportKey?: string } | { kind: "invalid" | "failed" };

// Each operation has a dedicated worker. Protocol messages leave it, and the export key of a
// sign-in, which can unlock an encrypted account.
let password: string;
let exportKey: string | undefined;
let finish: ((response: string) => string | undefined) | undefined;

async function handle(command: Command) {
  await ready;
  if (command.kind === "finish") {
    exportKey = undefined;
    const value = finish?.(command.response);
    finish = undefined;
    return value;
  }
  if (command.kind !== "rekey") password = command.password;
  if (command.kind === "login") {
    const { clientLoginState, startLoginRequest } = client.startLogin({ password });
    finish = (loginResponse) => {
      const result = client.finishLogin({ password, clientLoginState, loginResponse });
      exportKey = result?.exportKey;
      return result?.finishLoginRequest;
    };
    return startLoginRequest;
  }
  const { clientRegistrationState, registrationRequest } = client.startRegistration({ password });
  finish = (registrationResponse) =>
    client.finishRegistration({ password, clientRegistrationState, registrationResponse })
      .registrationRecord;
  return registrationRequest;
}

globalThis.addEventListener("message", async (event: MessageEvent<Command>) => {
  try {
    const value = await handle(event.data);
    globalThis.postMessage(
      (value ? { kind: "message", value, exportKey } : { kind: "invalid" }) satisfies Reply
    );
  } catch {
    globalThis.postMessage({ kind: "failed" } satisfies Reply);
  }
});
