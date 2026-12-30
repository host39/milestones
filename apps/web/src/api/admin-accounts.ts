import {
  authRoutes,
  listUsersQuerySchema,
  updateUserRequestSchema,
  userBodySchema,
  userListBodySchema,
} from "@rsauth/contracts";
import { serverFetch } from "@web/api/browser";
import { readError } from "@web/api/errors";

type Request = { owner: string; signal: AbortSignal };

export async function adminAccounts(request: Request, offset: number, limit: number) {
  const query = listUsersQuerySchema.parse({ offset, limit });
  const search = new URLSearchParams({ offset: String(query.offset), limit: String(query.limit) });
  const response = await serverFetch(`${authRoutes.users}?${search}`, request);
  if (!response.ok) throw await readError(response);
  return userListBodySchema.parse(await response.json());
}

export async function manageAccount(
  request: Request,
  id: string,
  action: "approve" | "disable" | "enable"
) {
  const response =
    action === "approve"
      ? await serverFetch(authRoutes.approveUser(id), { ...request, method: "POST" })
      : await serverFetch(authRoutes.user(id), {
          ...request,
          method: "PATCH",
          body: updateUserRequestSchema.parse({ disabled: action === "disable" }),
        });
  if (!response.ok) throw await readError(response);
  const { data } = userBodySchema.parse(await response.json());
  if (
    data.id !== id ||
    (action === "approve" ? data.pending : data.disabled !== (action === "disable"))
  ) {
    throw new Error("An unexpected account update response");
  }
}
