import { authRoutes, sessionListBodySchema } from "@rsauth/contracts";
import { serverFetch } from "@web/api/browser";
import { readError } from "@web/api/errors";

type Request = { owner: string; signal: AbortSignal };

export async function activeSessions(request: Request) {
  const response = await serverFetch(authRoutes.sessions, request);
  if (response.status === 404) return null;
  if (!response.ok) throw await readError(response);
  return sessionListBodySchema.parse(await response.json()).items;
}

export async function endSessions(request: Request, id?: string) {
  const route = id ? authRoutes.session(id) : authRoutes.revokeOtherSessions;
  const response = await serverFetch(route, { ...request, method: id ? "DELETE" : "POST" });
  if (!response.ok) throw await readError(response);
  if (response.status !== 204) throw new Error("An unexpected session revocation response");
}
