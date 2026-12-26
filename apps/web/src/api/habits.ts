import { authRoutes, opaqueLoginStartBodySchema, signInBodySchema } from "@rsauth/contracts";
import { decode } from "@web/api/planning";
import { deviceToken, keepDevice } from "@web/auth/device";
import { openWorker } from "@web/auth/password";
import { z } from "zod";

const origin = z.string().refine((value) => {
  try {
    const url = new URL(value);
    return (
      url.protocol === "https:" && value === url.origin && /^[A-Za-z0-9:./[\]-]{1,255}$/.test(value)
    );
  } catch {
    return false;
  }
});
const connection = z.strictObject({ apiOrigin: origin, webOrigin: origin });
const id = z
  .string()
  .regex(/^[A-Za-z0-9._~-]{1,200}$/)
  .refine((value) => value !== "." && value !== "..");
const habit = z.object({ id, name: z.string().min(1).max(120), archived: z.boolean() });
const habits = z.object({ items: z.array(habit).max(100), total: z.number().int().nonnegative() });
const summary = z.strictObject({
  totalCompletions: z.number().int().nonnegative(),
  lastCompletion: z.iso.date().nullable(),
  nextOccurrence: z.iso.date().nullable(),
});
const deviceOnly = z.object({ code: z.literal("VAULT_CLOSED") });
const civilDay = new Intl.DateTimeFormat("sv-SE", {
  year: "numeric",
  month: "2-digit",
  day: "2-digit",
});

export type HabitsConnection = z.infer<typeof connection>;
export type Habit = z.infer<typeof habit>;
export type HabitSummary = z.infer<typeof summary>;

export class HabitsSignInError extends Error {
  constructor(
    readonly status: number,
    message: string,
    readonly code?: "VAULT_CLOSED"
  ) {
    super(message);
  }
}

export async function getHabitsConnection(signal: AbortSignal): Promise<HabitsConnection | null> {
  const response = await fetch("/habits-connection.json", {
    cache: "no-store",
    credentials: "same-origin",
    mode: "same-origin",
    redirect: "error",
    signal: AbortSignal.any([signal, AbortSignal.timeout(10000)]),
  });
  if (response.status === 404) return null;
  if (!response.ok) throw new Error("Couldn’t load the Habits connection.");
  const value = await decode(response, connection);
  if (value.apiOrigin === window.location.origin) {
    throw new Error("Habits needs a separate API origin.");
  }
  return value;
}

function request(
  apiOrigin: string,
  path: string,
  signal: AbortSignal,
  { body, token }: { body?: object; token?: string } = {}
) {
  const headers = new Headers();
  if (body) headers.set("Content-Type", "application/json");
  if (token) headers.set("Authorization", `Bearer ${token}`);
  return fetch(`${apiOrigin}/api${path}`, {
    method: body ? "POST" : "GET",
    headers,
    body: body && JSON.stringify(body),
    cache: "no-store",
    credentials: "omit",
    mode: "cors",
    redirect: "error",
    referrerPolicy: "no-referrer",
    signal: AbortSignal.any([signal, AbortSignal.timeout(15000)]),
  });
}

function check(response: Response) {
  if (response.status === 202)
    throw new HabitsSignInError(
      202,
      "This Habits account requires a second sign-in step. Milestones does not support that step yet."
    );
  if (response.status === 401)
    throw new HabitsSignInError(401, "Habits sign-in was refused or has expired.");
  if (response.status === 403)
    throw new HabitsSignInError(403, "This account cannot access Habits.");
  // Habits refuses its plaintext routes this way.
  if (response.status === 409)
    throw new HabitsSignInError(
      409,
      "Encryption is on for this Habits account, so Milestones cannot read it."
    );
  if (response.status === 429)
    throw new HabitsSignInError(429, "Too many Habits sign-in attempts. Try again later.");
  if (response.status !== 200)
    throw new HabitsSignInError(response.status, "Habits could not complete the request.");
  return response;
}

export async function signInHabits(
  config: HabitsConnection,
  username: string,
  password: string,
  signal: AbortSignal
): Promise<HabitsSession> {
  const { apiOrigin } = connection.parse(config);
  if (apiOrigin === window.location.origin) throw new Error("Habits needs a separate API origin.");
  signal.throwIfAborted();
  const worker = openWorker();
  const cancel = () => worker.close();
  signal.addEventListener("abort", cancel, { once: true });
  try {
    const credentialRequest = await worker.ask({ kind: "login", password });
    const start = check(
      await request(apiOrigin, authRoutes.opaqueLoginStart, signal, {
        body: { username, credentialRequest, device: deviceToken(apiOrigin, username) },
      })
    );
    const {
      data: { login, credentialResponse },
    } = await decode(start, opaqueLoginStartBodySchema);
    const credentialFinalization = await worker.ask({
      kind: "finish",
      response: credentialResponse,
    });
    const finish = check(
      await request(apiOrigin, authRoutes.opaqueLoginFinish, signal, {
        body: {
          login,
          credentialFinalization,
          serverProof: await worker.serverProof(apiOrigin),
        },
      })
    );
    const {
      data: { token, user, device },
    } = await decode(finish, signInBodySchema);
    keepDevice(apiOrigin, username, device);
    if (!token || user.pending || user.disabled) {
      if (token) revoke(apiOrigin, token);
      throw new HabitsSignInError(403, "This account cannot access Habits.");
    }
    if (signal.aborted) {
      revoke(apiOrigin, token);
      signal.throwIfAborted();
    }
    return new HabitsSession(apiOrigin, token);
  } finally {
    signal.removeEventListener("abort", cancel);
    worker.close();
  }
}

function revoke(apiOrigin: string, token: string) {
  void request(apiOrigin, authRoutes.logout, AbortSignal.timeout(5000), { body: {}, token }).catch(
    () => undefined
  );
}

export class HabitsSession {
  readonly #apiOrigin: string;
  #token: string | undefined;
  readonly #lifetime = new AbortController();

  constructor(apiOrigin: string, token: string) {
    this.#apiOrigin = origin.parse(apiOrigin);
    this.#token = token;
  }

  close() {
    const token = this.#token;
    this.#token = undefined;
    this.#lifetime.abort();
    if (token) revoke(this.#apiOrigin, token);
  }

  async #read(path: string, signal: AbortSignal) {
    const token = this.#token;
    if (!token) throw new HabitsSignInError(401, "Sign in to Habits again.");
    const response = await request(
      this.#apiOrigin,
      path,
      AbortSignal.any([signal, this.#lifetime.signal]),
      { token }
    );
    if (response.status === 401) {
      this.#token = undefined;
      this.#lifetime.abort();
    }
    if (response.status === 403) {
      const error: unknown = await response.json().catch(() => undefined);
      if (deviceOnly.safeParse(error).success) {
        throw new HabitsSignInError(
          403,
          "This Habits account is set to Only My Devices. Open Habits to view its summary.",
          "VAULT_CLOSED"
        );
      }
    }
    return check(response);
  }

  async list(signal: AbortSignal): Promise<Habit[]> {
    const all: Habit[] = [];
    for (let offset = 0; offset < 1000; offset += 100) {
      const result = await decode(
        await this.#read(`/v1/habits?limit=100&offset=${offset}`, signal),
        habits
      );
      all.push(...result.items);
      if (result.items.length < 100 || all.length >= result.total) return all;
    }
    throw new Error("This Habits account has too many habits to choose from.");
  }

  async summary(habitId: string, signal: AbortSignal): Promise<HabitSummary> {
    const path = `/v1/habits/${encodeURIComponent(id.parse(habitId))}/summary?on=${civilDay.format(new Date())}`;
    const { data } = await decode(
      await this.#read(path, signal),
      z.strictObject({ data: summary })
    );
    return data;
  }
}

export function habitPage(config: HabitsConnection, habitId: string): string {
  return `${origin.parse(config.webOrigin)}/habits/${encodeURIComponent(id.parse(habitId))}`;
}
