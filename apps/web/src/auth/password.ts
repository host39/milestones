import {
  authRoutes,
  bindToServer,
  type MfaChallengeResponse,
  mfaChallengeBodySchema,
  opaqueConfirmRequestSchema,
  opaqueLoginStartBodySchema,
  opaquePasswordFinishRequestSchema,
  opaquePasswordStartBodySchema,
  opaquePasswordStartRequestSchema,
  opaqueRegisterStartBodySchema,
  type PasswordSetResponse,
  type RecoveryPost,
} from "@rsauth/contracts";
import { serverFetch } from "@web/api/browser";
import { ApiError, readError } from "@web/api/errors";
import { AuthError, enroll, ownerPost, readSetup, request, sessionBody } from "@web/auth/api";
import { deviceToken, keepDevice } from "@web/auth/device";
import { messages } from "@web/auth/messages";
import type {
  Command,
  EnrollmentAnswer,
  EnrollmentCommand,
  EnrollmentReply,
  Reply,
} from "@web/auth/worker";
import { call, rememberName } from "@web/encryption/client";

type Registration = { displayName: string; setupToken?: string };

type Ask = (command: Command) => Promise<string>;

function passwordWorker() {
  return new Worker(new URL("@web/auth/worker.ts", import.meta.url), {
    type: "module",
    name: "opaque",
  });
}

/** Keep OPAQUE in the network-disabled worker. The page forwards just the enrollment rounds. */
export function enrollRecoveryPassword(
  post: RecoveryPost,
  signal: AbortSignal,
  enrollment: string,
  password: string,
  minLength: number
): Promise<PasswordSetResponse> {
  return new Promise((resolve, reject) => {
    signal.throwIfAborted();
    const worker = passwordWorker();
    function stop() {
      signal.removeEventListener("abort", cancel);
      window.clearTimeout(timeout);
      worker.terminate();
    }
    function fail(error: unknown) {
      stop();
      reject(error);
    }
    function cancel() {
      fail(signal.reason);
    }
    const timeout = window.setTimeout(() => fail(new Error("Enrollment timed out.")), 60_000);
    signal.addEventListener("abort", cancel, { once: true });
    worker.onerror = worker.onmessageerror = () => fail(new Error("Enrollment failed."));
    worker.onmessage = async ({ data }: MessageEvent<EnrollmentReply>) => {
      if (data.kind === "enrolled") {
        stop();
        resolve(data.data);
        return;
      }
      if (
        data.kind !== "enrollmentRequest" ||
        (data.path !== authRoutes.opaqueEnrollStart && data.path !== authRoutes.opaqueEnrollFinish)
      ) {
        fail(new Error("Enrollment failed."));
        return;
      }
      try {
        const body = await post(data.path, data.body);
        worker.postMessage({ kind: "enrollmentAnswer", body } satisfies EnrollmentAnswer);
      } catch (error) {
        fail(error);
      }
    };
    worker.postMessage({
      kind: "enroll",
      enrollment,
      password,
      minLength,
    } satisfies EnrollmentCommand);
  });
}

export function openWorker() {
  const worker = passwordWorker();
  let closed = false;
  let exportKey: string | undefined;
  let sessionKey: string | undefined;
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
        if (data.kind === "message") {
          ({ exportKey, sessionKey } = data);
          resolve(data.value);
        } else if (data.kind === "invalid")
          reject(new AuthError(401, messages.errors.INVALID_CREDENTIALS, "INVALID_CREDENTIALS"));
        else reject(new Error());
      };
      worker.postMessage(command);
    });
  /** `server` is the address that this client sends the sign-in to. */
  const serverProof = async (server: string) => {
    if (!sessionKey) throw new Error();
    return bindToServer(server, sessionKey);
  };
  return { ask, close, exportKey: () => exportKey, serverProof };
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

let recent: { username: string; key: string } | undefined;

export function discardExportKey() {
  recent = undefined;
}

/** The export key of a sign-in that just finished, once. */
export function takeExportKey(username: string) {
  const taken = recent;
  recent = undefined;
  return taken?.username.toLowerCase() === username.toLowerCase() ? taken.key : undefined;
}

function keepExportKey(username: string, key: string | undefined) {
  if (!key) return;
  const kept = { username, key };
  recent = kept;
  window.setTimeout(() => {
    if (recent === kept) recent = undefined;
  }, 60_000);
}

/** The export key of the account's password. The account signs in with it again. */
export async function readExportKey(username: string, password: string) {
  const worker = openWorker();
  const { ask, close, exportKey } = worker;
  try {
    await login(worker, username, await ask({ kind: "login", password }));
    const key = exportKey();
    if (!key) throw new Error();
    return key;
  } finally {
    close();
  }
}

async function loginProof(
  { ask, serverProof }: ReturnType<typeof openWorker>,
  username: string,
  credentialRequest: string
) {
  const start = await request(authRoutes.opaqueLoginStart, {
    username,
    credentialRequest,
    device: deviceToken(location.origin, username),
  });
  const { login, credentialResponse } = opaqueLoginStartBodySchema.parse(await start.json()).data;
  const credentialFinalization = await ask({
    kind: "finish",
    response: credentialResponse,
  });
  return { login, credentialFinalization, serverProof: await serverProof(location.origin) };
}

export async function confirmPassword(owner: string, username: string, password: string) {
  const worker = openWorker();
  try {
    const proof = await loginProof(worker, username, await worker.ask({ kind: "login", password }));
    await ownerPost(owner, authRoutes.opaqueConfirm, opaqueConfirmRequestSchema.parse(proof));
  } finally {
    worker.close();
  }
}

async function login(
  worker: ReturnType<typeof openWorker>,
  username: string,
  credentialRequest: string
) {
  const proof = await loginProof(worker, username, credentialRequest);
  const finish = await request(authRoutes.opaqueLoginFinish, proof);
  if (finish.status !== 200 && finish.status !== 202) throw new Error();
  const schema = finish.status === 202 ? mfaChallengeBodySchema : sessionBody;
  const { data } = schema.parse(await finish.json());
  keepDevice(location.origin, username, data.device);
  return data;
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
  const worker = openWorker();
  const { ask, close, exportKey } = worker;
  let retained = false;
  try {
    const first = await ask({ kind: account ? "register" : "login", password });
    if (account) {
      await register(ask, { username, registrationRequest: first }, account);
      return;
    }
    const result = await login(worker, username, first);
    rememberName(username);
    keepExportKey(username, exportKey());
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

type PasswordStart = ReturnType<typeof opaquePasswordStartRequestSchema.parse>;
type PasswordFinish = ReturnType<typeof opaquePasswordFinishRequestSchema.parse>;

export type PasswordTransport = {
  server: string;
  passwordMinLength(): Promise<number>;
  start(body: PasswordStart): Promise<unknown>;
  finish(body: PasswordFinish): Promise<void>;
  updateSlot?(exportKey: string): Promise<void>;
};

export function browserPassword(owner: string): PasswordTransport {
  return {
    server: location.origin,
    async passwordMinLength() {
      return (await readSetup()).passwordMinLength;
    },
    async start(body) {
      const response = await serverFetch(authRoutes.opaquePasswordStart, { owner, body });
      if (!response.ok) throw await readError(response);
      return response.json();
    },
    async finish(body) {
      const response = await serverFetch(authRoutes.opaquePasswordFinish, { owner, body });
      if (!response.ok) throw await readError(response);
      if (response.status !== 200) throw new Error("Unexpected password change response");
    },
    async updateSlot(exportKey) {
      const slot = (await call("vault")).slots.find(({ kind }) => kind === "password");
      if (slot) await call("addWay", { kind: "password", label: slot.label, exportKey }, slot.id);
    },
  };
}

export async function changePassword(
  owner: string,
  username: string,
  current: string,
  password: string,
  transport: PasswordTransport = browserPassword(owner)
) {
  const old = openWorker();
  const replacement = openWorker();
  try {
    const [credentialRequest, registrationRequest] = await Promise.all([
      old.ask({ kind: "login", password: current }),
      replacement.ask({ kind: "register", password }),
    ]);
    const start = await transport.start(
      opaquePasswordStartRequestSchema.parse({
        credentialRequest,
        registrationRequest,
        device: deviceToken(transport.server, username),
      })
    );
    const { change, credentialResponse, registrationResponse } =
      opaquePasswordStartBodySchema.parse(start).data;
    const [credentialFinalization, registrationRecord] = await Promise.all([
      old.ask({ kind: "finish", response: credentialResponse }),
      replacement.ask({ kind: "finish", response: registrationResponse }),
    ]);
    await transport.finish(
      opaquePasswordFinishRequestSchema.parse({
        change,
        credentialFinalization,
        serverProof: await old.serverProof(transport.server),
        registrationRecord,
      })
    );
    const key = replacement.exportKey();
    if (key && transport.updateSlot) {
      try {
        await transport.updateSlot(key);
      } catch {
        throw new ApiError(
          "Password changed. This device couldn’t update the password unlock method.",
          409,
          "PASSWORD_SLOT_REFRESH_FAILED"
        );
      }
    }
    discardExportKey();
  } finally {
    old.close();
    replacement.close();
  }
}
