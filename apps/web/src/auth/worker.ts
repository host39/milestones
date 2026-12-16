import { client, ready } from "@serenity-kit/opaque";

export type Command =
  | { kind: "login" | "register"; password: string }
  | { kind: "finish"; response: string }
  | { kind: "rekey" };

export type Reply = { kind: "message"; value: string } | { kind: "invalid" | "failed" };

// Each operation has a dedicated worker. Only protocol messages leave it, never export keys.
let password: string;
let finish: ((response: string) => string | undefined) | undefined;

async function handle(command: Command) {
  await ready;
  if (command.kind === "finish") {
    const value = finish?.(command.response);
    finish = undefined;
    return value;
  }
  if (command.kind !== "rekey") password = command.password;
  if (command.kind === "login") {
    const { clientLoginState, startLoginRequest } = client.startLogin({ password });
    finish = (loginResponse) =>
      client.finishLogin({ password, clientLoginState, loginResponse })?.finishLoginRequest;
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
      (value ? { kind: "message", value } : { kind: "invalid" }) satisfies Reply
    );
  } catch {
    globalThis.postMessage({ kind: "failed" } satisfies Reply);
  }
});
