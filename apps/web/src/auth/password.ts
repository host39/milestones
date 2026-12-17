import {
  authRoutes,
  type MfaChallengeResponse,
  mfaChallengeBodySchema,
  opaqueLoginStartBodySchema,
  opaqueRegisterStartBodySchema,
} from "@rsauth/contracts";
import { AuthError, enroll, request, sessionBody } from "@web/auth/api";
import { messages } from "@web/auth/messages";
import type { Command, Reply } from "@web/auth/worker";

type Registration = { displayName: string; setupToken?: string };

type Ask = (command: Command) => Promise<string>;

export function openWorker() {
  const worker = new Worker(new URL("@web/auth/worker.ts", import.meta.url), {
    type: "module",
    name: "opaque",
  });
  let closed = false;
  let cancel: (() => void) | undefined;
  const close = () => {
    closed = true;
    worker.terminate();
    cancel?.();
  };
  const ask: Ask = (command) =>
    new Promise((resolve, reject) => {
      if (closed) return reject(new Error());
      const timeout = window.setTimeout(close, 15000);
      cancel = () => {
        window.clearTimeout(timeout);
        reject(new Error());
      };
      worker.onerror = worker.onmessageerror = close;
      worker.onmessage = ({ data }: MessageEvent<Reply>) => {
        window.clearTimeout(timeout);
        cancel = undefined;
        if (data.kind === "message") resolve(data.value);
        else if (data.kind === "invalid")
          reject(new AuthError(401, messages.errors.INVALID_CREDENTIALS));
        else reject(new Error());
      };
      worker.postMessage(command);
    });
  return { ask, close };
}

async function register(
  ask: Ask,
  body:
    | { username: string; registrationRequest: string }
    | { rekey: string; registrationRequest: string },
  account?: Registration
) {
  const start = await request(
    account ? authRoutes.opaqueRegisterStart : authRoutes.opaqueRekeyStart,
    body
  );
  const { registration, registrationResponse } = opaqueRegisterStartBodySchema.parse(
    await start.json()
  ).data;
  const registrationRecord = await ask({ kind: "finish", response: registrationResponse });
  const finish = await request(
    account ? authRoutes.opaqueRegisterFinish : authRoutes.opaqueRekeyFinish,
    { registration, registrationRecord, ...account }
  );
  if (account) {
    if (finish.status !== 201) throw new Error();
    sessionBody.parse(await finish.json());
  } else if (finish.status !== 204) throw new Error();
}

async function login(ask: Ask, username: string, credentialRequest: string) {
  const start = await request(authRoutes.opaqueLoginStart, { username, credentialRequest });
  const { login, credentialResponse } = opaqueLoginStartBodySchema.parse(await start.json()).data;
  const credentialFinalization = await ask({
    kind: "finish",
    response: credentialResponse,
  });
  const finish = await request(authRoutes.opaqueLoginFinish, { login, credentialFinalization });
  if (finish.status === 202) return mfaChallengeBodySchema.parse(await finish.json()).data;
  if (finish.status !== 200) throw new Error();
  return sessionBody.parse(await finish.json()).data;
}

export type Challenge = {
  step: MfaChallengeResponse;
  secret?: string;
  rotate?: () => void;
  close: () => void;
};

export async function authenticate(
  username: string,
  password: string,
  account?: Registration
): Promise<Challenge | undefined> {
  const { ask, close } = openWorker();
  let retained = false;
  try {
    const first = await ask({ kind: account ? "register" : "login", password });
    if (account) {
      await register(ask, { username, registrationRequest: first }, account);
      return;
    }
    const result = await login(ask, username, first);
    const { rekey } = result;
    let rotating = false;
    const rotate = rekey
      ? () => {
          // A session is already established. Transfer worker ownership to the best-effort
          // rotation so unmounting the form cannot interrupt it or delay the session refresh.
          rotating = true;
          void rotateRecord(ask, rekey).finally(close);
        }
      : undefined;
    if ("challenge" in result) {
      const secret =
        result.status === "mfa_enrollment_required" ? await enroll(result.challenge) : undefined;
      retained = Boolean(rotate);
      return {
        step: result,
        secret,
        rotate,
        close: () => {
          if (!rotating) close();
        },
      };
    }
    retained = Boolean(rotate);
    rotate?.();
  } finally {
    if (!retained) close();
  }
}

async function rotateRecord(ask: Ask, rekey: string) {
  try {
    const registrationRequest = await ask({ kind: "rekey" });
    await register(ask, { rekey, registrationRequest });
  } catch {
    // RSAuth offers a failed rotation again at the next sign-in.
  }
}
