import {
  authRoutes,
  detailsResponseSchema,
  errorResponseSchema,
  type MfaChallengeResponse,
  mfaVerifyRequestSchema,
  REQUEST_ID_HEADER,
  retryAfterSecs,
  setupStatusBodySchema,
  signInResponseSchema,
  totpConfirmRequestSchema,
  totpSetupBodySchema,
  userBodySchema,
  webauthnRequestBodySchema,
  webauthnVerifyRequestSchema,
} from "@rsauth/contracts";
import { messages } from "@web/auth/messages";

// The browser transport sets the session cookie and removes the bearer from the response.
export const sessionBody = detailsResponseSchema(
  signInResponseSchema.omit({ token: true }).strict()
);

export class AuthError extends Error {
  constructor(
    readonly status: number,
    message: string
  ) {
    super(message);
  }
}

export function explain(error: unknown) {
  return error instanceof AuthError ? error.message : messages.failure;
}

export async function request(path: string, body?: object) {
  const headers = new Headers({ [REQUEST_ID_HEADER]: crypto.randomUUID() });
  if (body) {
    headers.set("Content-Type", "application/json");
    headers.set("X-Milestones-CSRF", "1");
  }
  const response = await fetch(`/web/api${path}`, {
    method: body ? "POST" : "GET",
    headers,
    body: JSON.stringify(body),
    cache: "no-store",
    credentials: "same-origin",
    mode: "same-origin",
    redirect: "error",
    signal: AbortSignal.timeout(20000),
  });
  if (!response.ok) {
    const { data } = errorResponseSchema.safeParse(await response.json().catch(() => null));
    const code = data?.code;
    const message =
      code && Object.hasOwn(messages.errors, code)
        ? messages.errors[code as keyof typeof messages.errors]
        : messages.failure;
    const wait = data && retryAfterSecs(data);
    throw new AuthError(response.status, wait ? `${message} ${messages.retryIn(wait)}` : message);
  }
  return response;
}

export async function current() {
  try {
    const response = await request(authRoutes.me);
    const { data } = userBodySchema.parse(await response.json());
    return { kind: "account", user: data } as const;
  } catch (error) {
    if (!(error instanceof AuthError && error.status === 401)) throw error;
  }
  const response = await request(authRoutes.setup);
  const { data } = setupStatusBodySchema.parse(await response.json());
  return { kind: "guest", setup: data } as const;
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
  const publicKey = PublicKeyCredential.parseRequestOptionsFromJSON(data);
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
