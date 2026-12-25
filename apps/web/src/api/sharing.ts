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
import {
  decode,
  decodePeople,
  planningResponse,
  readItems,
  taskETag,
  taskPath,
} from "@web/api/planning";
import { z } from "zod";

/** A goal or project that people share. */
export type SharedItem = { kind: SharedKindDto; id: string; title: string };
export type HiddenShare = z.infer<typeof sharedSchema.shape.unavailable.element>;
type Request = { owner: string; signal: AbortSignal; confirmedContact?: string };

const memberList = listResponseSchema(memberSchema);
const invitationList = listResponseSchema(invitationSchema);
const shared = detailsResponseSchema(
  sharedSchema.extend({
    goals: z.array(z.unknown()),
    projects: z.array(z.unknown()),
    unavailable: z.array(z.unknown()),
  })
);
const identity = z.object({ id: z.uuidv7() });
const membership = { owner: z.string(), role: z.enum(["viewer", "editor"]) };
const sharedIdentity = {
  goal: z.object({ goal: identity, ...membership }),
  project: z.object({ project: identity, ...membership }),
};
const task = detailsResponseSchema(taskSchema);

function membersPath({ kind, id }: Pick<SharedItem, "kind" | "id">) {
  return `/v1/${kind}s/${encodeURIComponent(id)}/members`;
}

/** Includes separate grants through a goal and project for their owner. */
export async function listMemberships(item: Pick<SharedItem, "kind" | "id">, request: Request) {
  return (await decodePeople(await planningResponse(membersPath(item), request), memberList)).items;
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
  const { data } = await decode(await planningResponse("/v1/shared", request), shared);
  const hidden = readItems(data.unavailable, sharedSchema.shape.unavailable.element);
  const goals = readItems(data.goals, sharedSchema.shape.goals.element, (row) => {
    const parsed = sharedIdentity.goal.safeParse(row);
    if (parsed.success)
      hidden.push({
        kind: "goal",
        id: parsed.data.goal.id,
        owner: parsed.data.owner,
        role: parsed.data.role,
      });
  });
  const projects = readItems(data.projects, sharedSchema.shape.projects.element, (row) => {
    const parsed = sharedIdentity.project.safeParse(row);
    if (parsed.success)
      hidden.push({
        kind: "project",
        id: parsed.data.project.id,
        owner: parsed.data.owner,
        role: parsed.data.role,
      });
  });
  return {
    goals,
    projects,
    hidden,
    omitted:
      data.goals.length +
      data.projects.length +
      data.unavailable.length -
      goals.length -
      projects.length,
  };
}

export async function listInvitations(request: Request) {
  return (await decodePeople(await planningResponse("/v1/invitations", request), invitationList))
    .items;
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
