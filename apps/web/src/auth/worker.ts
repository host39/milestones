import { enrollPassword, type PasswordSetResponse, type RecoveryPost } from "@rsauth/contracts";
import { client, ready } from "@serenity-kit/opaque";

export type Command =
  | { kind: "login" | "register"; password: string }
  | { kind: "finish"; response: string }
  | { kind: "rekey" };

export type Reply =
  | { kind: "message"; value: string; exportKey?: string; sessionKey?: string }
  | { kind: "invalid" | "failed" };

export type EnrollmentCommand = {
  kind: "enroll";
  enrollment: string;
  password: string;
  minLength: number;
};

export type EnrollmentAnswer = { kind: "enrollmentAnswer"; body: unknown };

export type EnrollmentReply =
  | { kind: "enrollmentRequest"; path: string; body: unknown }
  | { kind: "enrolled"; data: PasswordSetResponse }
  | { kind: "failed" };

let enrollmentAnswer: ((body: unknown) => void) | undefined;

const enrollmentPost: RecoveryPost = (path, body) =>
  new Promise((resolve) => {
    enrollmentAnswer = resolve;
    globalThis.postMessage({ kind: "enrollmentRequest", path, body } satisfies EnrollmentReply);
  });

async function recoverEnrollment(command: EnrollmentCommand) {
  try {
    await ready;
    const data = await enrollPassword(
      enrollmentPost,
      client,
      command.enrollment,
      command.password,
      command.minLength
    );
    globalThis.postMessage({ kind: "enrolled", data } satisfies EnrollmentReply);
  } catch {
    globalThis.postMessage({ kind: "failed" } satisfies EnrollmentReply);
  }
}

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

globalThis.addEventListener(
  "message",
  async ({ data }: MessageEvent<Command | EnrollmentCommand | EnrollmentAnswer>) => {
    if (data.kind === "enrollmentAnswer") {
      const answer = enrollmentAnswer;
      enrollmentAnswer = undefined;
      answer?.(data.body);
      return;
    }
    if (data.kind === "enroll") {
      await recoverEnrollment(data);
      return;
    }
    try {
      const value = await handle(data);
      globalThis.postMessage(
        (value ? { kind: "message", value, ...keys } : { kind: "invalid" }) satisfies Reply
      );
    } catch {
      globalThis.postMessage({ kind: "failed" } satisfies Reply);
    }
  }
);
