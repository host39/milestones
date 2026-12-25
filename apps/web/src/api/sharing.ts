import {
  detailsResponseSchema,
  type InviteMemberRequest,
  invitationSchema,
  inviteMemberSchema,
  listResponseSchema,
  type MemberDto,
  type MemberRoleRequest,
  memberRoleSchema,
  memberSchema,
  type RoleDto,
  type SharedKindDto,
  setAssigneesSchema,
  sharedSchema,
  type TaskDto,
  taskSchema,
} from "@milestones/contracts";
import { ApiError } from "@web/api/errors";
import { decode, planningResponse, taskETag, taskPath } from "@web/api/planning";

/** A goal or project that people share. */
export type SharedItem = { kind: SharedKindDto; id: string; title: string };
type Request = { owner: string; signal: AbortSignal };

const memberList = listResponseSchema(memberSchema);
const invitationList = listResponseSchema(invitationSchema);
const shared = detailsResponseSchema(sharedSchema);
const task = detailsResponseSchema(taskSchema);

function membersPath({ kind, id }: Pick<SharedItem, "kind" | "id">) {
  return `/v1/${kind}s/${encodeURIComponent(id)}/members`;
}

/** Includes separate grants through a goal and project for their owner. */
export async function listMemberships(item: Pick<SharedItem, "kind" | "id">, request: Request) {
  return (await decode(await planningResponse(membersPath(item), request), memberList)).items;
}

/** Pickers and mentions need each person who joined once. */
export async function listMembers(item: Pick<SharedItem, "kind" | "id">, request: Request) {
  const people = new Map<string, MemberDto>();
  for (const member of await listMemberships(item, request)) {
    if (!member.joined) continue;
    const previous = people.get(member.id);
    if (!previous || previous.role === "viewer") people.set(member.id, member);
  }
  return [...people.values()];
}

export async function inviteMember(item: SharedItem, input: InviteMemberRequest, request: Request) {
  const body = inviteMemberSchema.parse(input);
  await planningResponse(membersPath(item), { ...request, method: "POST", body }, 204);
}

export async function changeRole(
  item: SharedItem,
  account: string,
  input: MemberRoleRequest,
  request: Request
) {
  const path = `${membersPath(item)}/${encodeURIComponent(account)}`;
  const body = memberRoleSchema.parse(input);
  await planningResponse(path, { ...request, method: "PATCH", body }, 204);
}

export async function removeMember(item: SharedItem, account: string, request: Request) {
  const path = `${membersPath(item)}/${encodeURIComponent(account)}`;
  await planningResponse(path, { ...request, method: "DELETE" });
}

/** The goals and projects others share with this account. */
export async function readShared(request: Request) {
  return (await decode(await planningResponse("/v1/shared", request), shared)).data;
}

export async function listInvitations(request: Request) {
  return (await decode(await planningResponse("/v1/invitations", request), invitationList)).items;
}

export async function answerInvitation(id: string, join: boolean, request: Request) {
  const path = `/v1/invitations/${encodeURIComponent(id)}`;
  await planningResponse(
    join ? `${path}/accept` : path,
    { ...request, method: join ? "POST" : "DELETE" },
    204
  );
}

export async function setAssignees(item: TaskDto, accountIds: string[], request: Request) {
  const response = await planningResponse(`${taskPath(item)}/assignees`, {
    ...request,
    method: "PUT",
    ifMatch: taskETag(item),
    body: setAssigneesSchema.parse({ accountIds }),
  });
  return (await decode(response, task)).data;
}

export function canEdit(role: RoleDto) {
  return role !== "viewer";
}

export function sessionEnded(error: unknown) {
  return (
    error instanceof ApiError &&
    (error.status === 401 || error.status === 403 || error.code === "ACCOUNT_CHANGED")
  );
}
