import {
  authRoutes,
  bindToServer,
  detailsResponseSchema,
  errorResponseSchema,
  forwardSetupRequestSchema,
  type MfaChallengeResponse,
  mfaVerifyRequestSchema,
  retryAfterSecs,
  setupStatusBodySchema,
  signInResponseSchema,
  totpConfirmRequestSchema,
  totpSetupBodySchema,
  userBodySchema,
  webauthnRequestBodySchema,
  webauthnVerifyRequestSchema,
} from "@rsauth/contracts";
import { browserFetch } from "@web/api/browser";
import { messages } from "@web/auth/messages";
import { rememberName } from "@web/encryption/client";

// The browser transport sets the session cookie and removes the bearer from the response.
export const sessionBody = detailsResponseSchema(
  signInResponseSchema.omit({ token: true }).strict()
);

export class AuthError extends Error {
  constructor(
    readonly status: number,
    message: string,
    readonly code?: string
  ) {
    super(message);
  }
}

export function explain(error: unknown) {
  return error instanceof AuthError ? error.message : messages.failure;
}

export async function request(path: string, body?: object) {
  return checked(await browserFetch(path, { body }));
}

async function checked(response: Response) {
  if (!response.ok) {
    const { data } = errorResponseSchema.safeParse(await response.json().catch(() => null));
    const code = data?.code;
    const message =
      code && Object.hasOwn(messages.errors, code)
        ? messages.errors[code as keyof typeof messages.errors]
        : messages.failure;
    const wait = data && retryAfterSecs(data);
    throw new AuthError(
      response.status,
      wait ? `${message} ${messages.retryIn(wait)}` : message,
      code
    );
  }
  return response;
}

export async function current(onDenial: () => Promise<boolean>) {
  try {
    const response = await request(authRoutes.me);
    const { data } = userBodySchema.parse(await response.json());
    return { kind: "account", user: data } as const;
  } catch (error) {
    if (!(error instanceof AuthError && (error.status === 401 || error.status === 403)))
      throw error;
    if (!(await onDenial())) return;
    if (error.status === 403) throw error;
  }
  const response = await request(authRoutes.setup);
  const { data } = setupStatusBodySchema.parse(await response.json());
  return { kind: "guest", setup: data } as const;
}

export async function forwardSignIn() {
  const response = await checked(await browserFetch(authRoutes.forwardSession, { method: "POST" }));
  rememberName("forward");
  return sessionBody.parse(await response.json()).data.user;
}

export async function claimForwardSetup(owner: string, setupToken: string) {
  const response = await browserFetch(authRoutes.forwardSetup, {
    owner,
    body: forwardSetupRequestSchema.parse({ setupToken }),
  });
  if (response.status === 412) {
    throw new AuthError(response.status, "The signed-in account changed. Refresh and try again.");
  }
  await checked(response);
  const { data } = userBodySchema.parse(await response.json());
  if (data.id !== owner || data.pending || data.role !== "administrator") throw new Error();
}

export async function logout() {
  try {
    const response = await request(authRoutes.logout, {});
    if (response.status !== 204) throw new Error();
  } catch (error) {
    if (!(error instanceof AuthError && error.status === 401)) throw error;
  }
}

export async function enroll(challenge: string) {
  const response = await request(authRoutes.totpBegin, { challenge });
  return totpSetupBodySchema.parse(await response.json()).data.secret;
}

async function securityKey(challenge: string) {
  const response = await request(authRoutes.webauthnBegin, { challenge });
  const { data } = webauthnRequestBodySchema.parse(await response.json());
  const publicKey = PublicKeyCredential.parseRequestOptionsFromJSON({
    ...data,
    challenge: await bindToServer(location.origin, data.challenge),
  });
  const credential = await navigator.credentials.get({ publicKey });
  if (!(credential instanceof PublicKeyCredential)) throw new Error();
  return webauthnVerifyRequestSchema.parse({ challenge, credential: credential.toJSON() });
}

export async function verify(step: MfaChallengeResponse, code?: string) {
  const { challenge, status } = step;
  const schema = status === "mfa_required" ? mfaVerifyRequestSchema : totpConfirmRequestSchema;
  const response =
    code === undefined
      ? await request(authRoutes.webauthnFinish, await securityKey(challenge))
      : await request(
          status === "mfa_required" ? authRoutes.mfaVerify : authRoutes.totpConfirm,
          schema.parse({ challenge, code })
        );
  if (response.status !== 200) throw new Error();
  sessionBody.parse(await response.json());
}
