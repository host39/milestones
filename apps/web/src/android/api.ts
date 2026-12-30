import {
  backupPasswordRequestSchema,
  backupPreviewSchema,
  createGoalRequestSchema,
  createProjectRequestSchema,
  createTaskRequestSchema,
  detailsResponseSchema,
  type ExportRequest,
  exportRequestSchema,
  goalSchema,
  iterationProgressSchema,
  type ListResponse,
  listResponseSchema,
  moveTaskRequestSchema,
  patchGoalRequestSchema,
  patchProjectRequestSchema,
  patchTaskRequestSchema,
  projectProgressSampleSchema,
  projectProgressSchema,
  projectSchema,
  roadmapDatesSchema,
  type SearchHitDto,
  searchHitSchema,
  taskSchema,
  type ViewLayoutDto,
  viewAggregatesSchema,
  viewSchema,
  wipStatusSchema,
} from "@milestones/contracts";
import type { Secret } from "@milestones/wasm";
import {
  opaqueLoginFinishRequestSchema,
  opaqueLoginStartRequestSchema,
  opaqueLoginStartResponseSchema,
  sessionResponseSchema,
  userResponseSchema,
} from "@rsauth/contracts";
import { checkRestore } from "@web/api/backups";
import { type AggregateGrouping, iterationProgressPageSize } from "@web/api/planning";
import { taskiesTimeEntriesSchema, taskiesTimeLinkSchema } from "@web/api/task-links";
import {
  type AssistantAccess,
  type ChatContext,
  changed,
  excludedProject,
  historyResponse,
  projectPrivacyResponse,
  providerResponse,
  readTurn,
} from "@web/assistant/api";
import { AuthError } from "@web/auth/api";
import { deviceToken, keepDevice } from "@web/auth/device";
import { messages, withPasswordRecovery } from "@web/auth/messages";
import { openWorker, type PasswordTransport } from "@web/auth/password";
import type { KeyAccess } from "@web/encryption/people";
import { explanationOf, type TypedKind } from "@web/encryption/ways";
import { collect } from "@web/planning/data";
import { z } from "zod";

type Command =
  | "connect"
  | "restore"
  | "start"
  | "finish"
  | "oidc_sign_in"
  | "sessions"
  | "end_sessions"
  | "password_policy"
  | "password_recovery"
  | "open_account_management"
  | "password_start"
  | "password_finish"
  | "goals"
  | "planning_progress"
  | "open_tasks"
  | "selected_tasks"
  | "search"
  | "projects"
  | "tasks"
  | "task"
  | "patch"
  | "goal_details"
  | "project_details"
  | "create"
  | "create_goal"
  | "create_project"
  | "views"
  | "table"
  | "table_aggregates"
  | "table_iteration_progress"
  | "project_progress"
  | "taskies_time_links"
  | "taskies_time_entries"
  | "board"
  | "move"
  | "roadmap"
  | "dates"
  | "bind"
  | "watch"
  | "stop"
  | "backup_save"
  | "backup_preview"
  | "backup_merge"
  | "backup_replace"
  | "backup_discard"
  | "ai_provider"
  | "ai_history"
  | "ai_save_reply"
  | "ai_clear_history"
  | "ai_project_privacy"
  | "ai_chat"
  | "ai_goal_chat"
  | "ai_task_chat"
  | "ai_view_chat"
  | "ai_cancel"
  | "unlock"
  | "acknowledge_start_over"
  | "start_over"
  | "recovery_key"
  | "vault_access"
  | "repair_server_key"
  | "password_slot"
  | "stay"
  | "sync"
  | "problems"
  | "key_of"
  | "accept_key"
  | "logout";
type Native = {
  __TAURI__: {
    core: {
      Channel: new () => { onmessage: (event: unknown) => void };
      invoke: (command: "app_info" | `plugin:reader|${Command}`, args?: object) => Promise<unknown>;
    };
  };
};

const { invoke, Channel } = (globalThis as typeof globalThis & Native).__TAURI__.core;

const guest = z.strictObject({
  origin: z.string().optional(),
  localOnly: z.boolean().optional(),
  password: z.boolean().optional(),
  passwordRecovery: z.boolean().optional(),
  administratorPasswordEnrollment: z.boolean().optional(),
  administratorMfaReset: z.boolean().optional(),
  oidc: z.string().optional(),
  providerAccounts: z.array(z.strictObject({ id: z.string(), name: z.string() })).optional(),
  loginUnavailable: z.boolean().optional(),
});
const account = z.strictObject({
  origin: z.string(),
  owner: userResponseSchema.shape.id,
  displayName: userResponseSchema.shape.displayName,
  username: userResponseSchema.shape.username,
  administrator: z.boolean(),
  expires: z.int().positive(),
  encryption: z.discriminatedUnion("state", [
    z.strictObject({
      state: z.literal("unlocked"),
      stay: z.boolean(),
      access: z.enum(["server", "end_to_end"]),
      renewing: z.boolean(),
    }),
    z.strictObject({
      state: z.literal("locked"),
      ways: z.array(z.enum(["password", "passphrase", "recovery_key", "security_key"])),
      rollback: z.boolean(),
      keyLost: z.boolean(),
      kid: z.string(),
      epoch: z.int(),
    }),
    z.strictObject({ state: z.literal("started_over") }),
    z.strictObject({ state: z.literal("unproven") }),
  ]),
});
export type Account = z.infer<typeof account>;
export type Connection = Account | z.infer<typeof guest>;

function chatCommand(context?: ChatContext) {
  if (context?.kind === "view") {
    return {
      command: "plugin:reader|ai_view_chat" as const,
      scope: { projectId: context.projectId, viewId: context.id, sendViewData: true },
    };
  }
  if (context?.kind === "task") {
    if (context.parentTaskId !== null) throw new Error();
    return {
      command: "plugin:reader|ai_task_chat" as const,
      scope: { projectId: context.projectId, taskId: context.id, sendTaskData: true },
    };
  }
  if (context?.kind === "goal") {
    return {
      command: "plugin:reader|ai_goal_chat" as const,
      scope: { goalId: context.id, sendGoalData: true },
    };
  }
  return {
    command: "plugin:reader|ai_chat" as const,
    scope: context ? { projectId: context.id, sendProjectData: true } : {},
  };
}

export function androidAssistant({ origin, owner }: Account): AssistantAccess {
  const session = { origin, owner };
  return {
    async load() {
      const result = await invoke("plugin:reader|ai_provider", session);
      return providerResponse.parse(result).data;
    },
    async history(signal) {
      signal.throwIfAborted();
      const result = await invoke("plugin:reader|ai_history", session);
      signal.throwIfAborted();
      return historyResponse.parse(result).data;
    },
    async saveReply(reply, signal) {
      signal.throwIfAborted();
      await invoke("plugin:reader|ai_save_reply", { ...session, ...reply });
      signal.throwIfAborted();
    },
    async clearHistory(signal) {
      signal.throwIfAborted();
      await invoke("plugin:reader|ai_clear_history", session);
      signal.throwIfAborted();
    },
    async privacy(projectId, signal, excluded) {
      signal.throwIfAborted();
      const setting = excluded === undefined ? {} : { excluded };
      const result = await invoke("plugin:reader|ai_project_privacy", {
        ...session,
        projectId,
        ...setting,
      });
      signal.throwIfAborted();
      return projectPrivacyResponse.parse(result).data.excluded;
    },
    async send(request, onText, signal, context) {
      const id = crypto.randomUUID();
      const cancel = () =>
        void invoke("plugin:reader|ai_cancel", { ...session, id }).catch(() => {});
      if (signal.aborted) return;
      signal.addEventListener("abort", cancel, { once: true });
      try {
        const { command, scope } = chatCommand(context);
        const result = await invoke(command, { ...session, ...request, ...scope, id });
        const { frames } = z.strictObject({ frames: z.string().max(512 * 1024) }).parse(result);
        const stream = new Response(frames).body;
        if (!signal.aborted && stream) await readTurn(stream, onText);
      } catch (failure) {
        const native = code(failure);
        if (native === changed || native === excludedProject) throw new Error(native);
        throw failure;
      } finally {
        signal.removeEventListener("abort", cancel);
      }
    },
  };
}

export async function restore() {
  if (!navigator.onLine) throw new Error();
  z.object({ platform: z.literal("android") }).parse(await invoke("app_info"));
  return z.union([guest, account]).parse(await invoke("plugin:reader|restore"));
}

export async function connect(origin: string) {
  return guest.parse(await invoke("plugin:reader|connect", { origin }));
}

export async function logout() {
  return guest.parse(await invoke("plugin:reader|logout"));
}

const sessionDetails = sessionResponseSchema.pick({
  id: true,
  current: true,
  userAgent: true,
  lastUsedAt: true,
  createdAt: true,
  ip: true,
});

export async function activeSessions({ origin, owner }: Pick<Account, "origin" | "owner">) {
  try {
    const result = await invoke("plugin:reader|sessions", { origin, owner });
    return listResponseSchema(sessionDetails).parse(result).items;
  } catch (failure) {
    if (code(failure) === "SESSIONS_UNAVAILABLE") return null;
    throw failure;
  }
}

export async function endSessions(
  { origin, owner }: Pick<Account, "origin" | "owner">,
  id?: string
) {
  await invoke("plugin:reader|end_sessions", {
    origin,
    owner,
    ...(id === undefined ? {} : { id }),
  });
}

export function passwordTransport({
  origin,
  owner,
}: Pick<Account, "origin" | "owner">): PasswordTransport {
  return {
    server: origin,
    async passwordMinLength() {
      const policy = z.object({ passwordMinLength: z.number().int().positive() });
      return policy.parse(await invoke("plugin:reader|password_policy", { origin, owner }))
        .passwordMinLength;
    },
    async start(body) {
      return { data: await invoke("plugin:reader|password_start", { origin, owner, ...body }) };
    },
    async finish(body) {
      await invoke("plugin:reader|password_finish", { origin, owner, ...body });
    },
    async updateSlot(exportKey) {
      await invoke("plugin:reader|password_slot", { origin, owner, exportKey });
    },
  };
}

export async function openPasswordRecovery(origin: string) {
  await invoke("plugin:reader|password_recovery", { origin });
}

export async function openAccountManagement({ origin, owner }: Account) {
  await invoke("plugin:reader|open_account_management", { origin, owner });
}

export async function signInOidc(origin: string, choice?: { account: string } | { name: string }) {
  return account.parse(await invoke("plugin:reader|oidc_sign_in", { origin, ...choice }));
}

/** `owner` signs in again to an account that is open. */
async function authenticate(origin: string, username: string, password: string, owner?: string) {
  const { ask, close, exportKey, serverProof } = openWorker();
  try {
    const credentialRequest = await ask({ kind: "login", password });
    const start = opaqueLoginStartRequestSchema.parse({
      username,
      credentialRequest,
      device: deviceToken(origin, username),
    });
    const { login, credentialResponse } = opaqueLoginStartResponseSchema
      .strict()
      .parse(await invoke("plugin:reader|start", { origin, owner, ...start }));
    const credentialFinalization = await ask({ kind: "finish", response: credentialResponse });
    const finish = opaqueLoginFinishRequestSchema.parse({
      login,
      credentialFinalization,
      serverProof: await serverProof(origin),
    });
    const { device, ...signedIn } = account
      .extend({ device: z.string().optional() })
      .parse(await invoke("plugin:reader|finish", { origin, ...finish }));
    keepDevice(origin, username, device);
    return { signedIn, exportKey: exportKey() };
  } finally {
    close();
  }
}

type Review = { reviewedKey: string; reviewedEpoch: number };

async function unlockWith(
  { origin, owner }: Account,
  secret: Secret,
  stay: boolean,
  review?: Review
) {
  return account.parse(
    await invoke("plugin:reader|unlock", { origin, owner, secret, stay, ...review })
  );
}

export async function signIn(origin: string, username: string, password: string) {
  const { signedIn, exportKey } = await authenticate(origin, username, password);
  const { encryption } = signedIn;
  if (!exportKey || encryption.state !== "locked" || !encryption.ways.includes("password"))
    return signedIn;
  try {
    return await unlockWith(signedIn, { kind: "password", exportKey }, true);
  } catch {
    // The person unlocks it with something else, and hears then what is wrong.
    return signedIn;
  }
}

export async function unlock(
  account: Account,
  kind: TypedKind,
  text: string,
  stay: boolean,
  review?: Review
) {
  if (kind === "passphrase") return unlockWith(account, { kind, passphrase: text }, stay, review);
  if (kind === "recovery_key") return unlockWith(account, { kind, key: text }, stay, review);
  const { origin, owner, username } = account;
  const { signedIn, exportKey } = await authenticate(origin, username, text, owner);
  if (!exportKey) throw new Error();
  return unlockWith(signedIn, { kind, exportKey }, stay, review);
}

export async function acknowledgeStartOver({ origin, owner }: Account) {
  return account.parse(await invoke("plugin:reader|acknowledge_start_over", { origin, owner }));
}

export async function startOver({ origin, owner, encryption }: Account) {
  if (encryption.state !== "locked") throw new Error("The vault changed.");
  return account.parse(
    await invoke("plugin:reader|start_over", { origin, owner, kid: encryption.kid })
  );
}

export async function recoveryKey({ origin, owner }: Account) {
  return z
    .object({ key: z.string() })
    .parse(await invoke("plugin:reader|recovery_key", { origin, owner })).key;
}

export async function changeAccess(
  { origin, owner }: Account,
  change: { access: "server" } | { access: "end_to_end"; key: string; passphrase: string }
) {
  return account.parse(await invoke("plugin:reader|vault_access", { origin, owner, ...change }));
}

export async function repairServerKey({ origin, owner }: Account) {
  await invoke("plugin:reader|repair_server_key", { origin, owner });
}

export async function stayUnlocked({ origin, owner }: Account, stay: boolean) {
  await invoke("plugin:reader|stay", { origin, owner, stay });
}

/** Reads what other devices changed in an encrypted account. */
export async function synchronize({ origin, owner, encryption }: Account) {
  if (encryption.state === "unlocked") await invoke("plugin:reader|sync", { origin, owner });
}

const person = z.object({ account: z.uuid(), code: z.string(), own: z.string() });
const keyCheck = person.extend({ standing: z.enum(["new", "changed", "accepted", "verified"]) });
const problem = z.object({
  code: z.enum([
    "UNREADABLE",
    "CLOSED",
    "SHARE_UNAVAILABLE",
    "CONTACT_UNAVAILABLE",
    "KEY_NEW",
    "KEY_CHANGED",
    "KEY_MISSING",
    "MEMBER_NEW",
    "MEMBER_LEFT",
    "UNFINISHED",
    "TASKS_ORPHANED",
    "ASSIGNMENTS_PENDING",
    "FILE_MISSING",
    "WENT_BACK",
  ]),
  target: z.object({ kind: z.enum(["goal", "project"]), id: z.uuid() }).nullable(),
  account: z.uuid().nullable(),
  name: z.string().nullable(),
  title: z.string().nullable(),
  count: z.int(),
});

export function androidKeys({ origin, owner, encryption }: Account): KeyAccess {
  const session = { origin, owner };
  return {
    async problems() {
      if (encryption.state !== "unlocked") return [];
      const found = await invoke("plugin:reader|problems", session);
      return z.object({ items: z.array(problem) }).parse(found).items;
    },
    async keyOf(account) {
      const found = await invoke("plugin:reader|key_of", { ...session, account });
      return z.object({ key: keyCheck.nullable() }).parse(found).key;
    },
    async accept({ account, code }, verified, target) {
      const accepted = { account, code, verified, ...(target && { target }) };
      await invoke("plugin:reader|accept_key", { ...session, ...accepted });
    },
    explain: (failure) => explanationOf(code(failure)) ?? message(failure),
  };
}

const goals = listResponseSchema(goalSchema.pick({ id: true, title: true, color: true }).strict());
const fields = {
  id: projectSchema.shape.id,
  title: projectSchema.shape.title,
  end: projectSchema.shape.end,
};
const projects = listResponseSchema(
  z.strictObject({
    ...fields,
    status: projectSchema.shape.status,
    start: projectSchema.shape.start,
    goalId: projectSchema.shape.goalId,
    archived: projectSchema.shape.archived,
  })
);
const progressRows = listResponseSchema(projectProgressSchema);
const task = z.strictObject({
  ...fields,
  status: taskSchema.shape.status,
  revision: taskSchema.shape.revision,
});
export type Task = z.infer<typeof task>;
const details = z.strictObject({
  id: taskSchema.shape.id,
  revision: taskSchema.shape.revision,
  title: taskSchema.shape.title,
  description: taskSchema.shape.description,
  priority: taskSchema.shape.priority,
  status: taskSchema.shape.status,
});
export type TaskDetails = z.infer<typeof details>;
export const detailFields = ["title", "description", "priority", "status"] as const;
export type DetailField = (typeof detailFields)[number];
export type Draft = Pick<TaskDetails, DetailField>;
const tasks = listResponseSchema(task);
const plannedTask = task.extend({
  projectId: taskSchema.shape.projectId,
  parentTaskId: taskSchema.shape.parentTaskId,
});
const plannedTasks = listResponseSchema(plannedTask);
export type PlannedTask = z.infer<typeof plannedTask>;
const hits = listResponseSchema(searchHitSchema);

const summary = z.strictObject({
  id: viewSchema.shape.id,
  projectId: viewSchema.shape.projectId,
  title: viewSchema.shape.title,
});
const views = z.strictObject({
  items: z.array(summary.extend({ layout: viewSchema.shape.layout })).max(100),
  /** Saved views that only the web app can show. */
  hidden: z.int().nonnegative(),
});
export type SavedViews = z.infer<typeof views>;
const view = summary.extend({ revision: viewSchema.shape.revision });
export const pageSize = 20;
const table = z.strictObject({
  view: view.extend({ filter: viewSchema.shape.filter, sort: viewSchema.shape.sort }),
  items: z
    .array(
      task
        .extend({
          projectId: taskSchema.shape.projectId,
          parentTaskId: z.null(),
          start: taskSchema.shape.start,
          priority: taskSchema.shape.priority,
          estimate: taskSchema.shape.estimate,
          trackedMinutes: taskSchema.shape.trackedMinutes,
        })
        .refine(({ start, end }) => !start || !end || start <= end)
    )
    .max(pageSize),
  total: z.int32().nonnegative(),
});
export type SavedTable = z.infer<typeof table>;
const tableAggregateReply = z.strictObject({
  revision: viewSchema.shape.revision,
  data: viewAggregatesSchema,
});

export async function readTableAggregates(
  { origin, owner }: Account,
  { projectId, id, revision }: SavedTable["view"],
  groupBy: AggregateGrouping
) {
  const response = tableAggregateReply.parse(
    await invoke("plugin:reader|table_aggregates", {
      origin,
      owner,
      project: projectId,
      view: id,
      revision,
      groupBy,
    })
  );
  if (response.revision !== revision || response.data.groups.some(({ kind }) => kind !== groupBy))
    throw new Error();
  return response.data;
}

const iterationProgressReply = z.strictObject({
  revision: viewSchema.shape.revision,
  items: z.array(iterationProgressSchema).max(iterationProgressPageSize),
  total: z.int32().nonnegative(),
});

export async function readTableIterationProgress(
  { origin, owner }: Account,
  { projectId, id, revision }: SavedTable["view"],
  offset: number
) {
  const page = iterationProgressReply.parse(
    await invoke("plugin:reader|table_iteration_progress", {
      origin,
      owner,
      project: projectId,
      view: id,
      revision,
      offset,
    })
  );
  if (
    page.revision !== revision ||
    page.items.length !== Math.max(0, Math.min(iterationProgressPageSize, page.total - offset))
  )
    throw new Error("Invalid iteration progress page");
  return page;
}

const progressHistory = detailsResponseSchema(z.array(projectProgressSampleSchema).max(366));

export async function readProjectHistory({ origin, owner }: Account, projectId: string) {
  const project = projectSchema.shape.id.parse(projectId);
  const response = progressHistory.parse(
    await invoke("plugin:reader|project_progress", { origin, owner, project })
  );
  if (
    response.data.some(
      (sample, index, samples) => index > 0 && sample.day <= samples[index - 1].day
    )
  )
    throw new Error("Unordered progress history");
  return response.data;
}

type ViewScope = { origin: string; owner: string; project: string };
export type Layout = ViewLayoutDto;
const board = z.strictObject({
  view,
  items: z.array(task).max(100),
  limits: z.array(wipStatusSchema).max(3),
});
export type SavedBoard = z.infer<typeof board>;

const roadmap = z.strictObject({
  view: view.extend({
    roadmapStartFieldId: viewSchema.shape.roadmapStartFieldId,
    roadmapEndFieldId: viewSchema.shape.roadmapEndFieldId,
  }),
  items: z.array(task.extend({ start: taskSchema.shape.start })).max(100),
});
export type SavedRoadmap = z.infer<typeof roadmap>;
export type Schedule = Pick<z.infer<typeof roadmapDatesSchema>, "start" | "end">;
export type Acknowledgement = z.infer<typeof roadmapDatesSchema> & {
  id: string;
  viewRevision: string;
};
function unique(items: { id: string }[]) {
  return new Set(items.map((row) => row.id)).size === items.length;
}

export async function readViews({ origin, owner }: Account, project: string) {
  const result = views.parse(await invoke("plugin:reader|views", { origin, owner, project }));
  if (result.items.some((row) => row.projectId !== project) || !unique(result.items))
    throw new Error();
  return result;
}

async function readView(args: ViewScope, layout: Layout, offset: number, selected: string) {
  if (layout === "table") {
    const result = table.parse(
      await invoke("plugin:reader|table", { ...args, view: selected, offset })
    );
    if (
      result.view.projectId !== args.project ||
      result.view.id !== selected ||
      result.items.some((row) => row.projectId !== args.project) ||
      !validPage(result, offset)
    )
      throw new Error();
    return { kind: "table" as const, ...result };
  }
  const response = await invoke(`plugin:reader|${layout}`, { ...args, view: selected });
  const result = layout === "roadmap" ? roadmap.parse(response) : board.parse(response);
  const { items, view } = result;
  if (view.projectId !== args.project || view.id !== selected || !unique(items)) throw new Error();
  if (!("limits" in result)) {
    const { roadmapStartFieldId, roadmapEndFieldId } = result.view;
    if (
      roadmapStartFieldId &&
      roadmapStartFieldId === roadmapEndFieldId &&
      result.items.some((row) => row.start !== row.end)
    )
      throw new Error();
    return { kind: "roadmap" as const, ...result, total: items.length };
  }
  checkLimits(result);
  return { kind: "board" as const, ...result, total: items.length };
}

function validPage(
  page: { items: { id: string }[]; total: number },
  offset: number,
  limit = pageSize
) {
  return (
    page.items.length === Math.max(0, Math.min(limit, page.total - offset)) && unique(page.items)
  );
}

function checkLimits({ items, limits }: SavedBoard) {
  const lanes = new Set<Task["status"]>();
  for (const { lane, count } of limits) {
    if (
      lane.kind !== "status" ||
      lanes.has(lane.status) ||
      count !== items.filter((row) => row.status === lane.status).length
    )
      throw new Error();
    lanes.add(lane.status);
  }
}

export async function moveCard(
  { origin, owner }: Account,
  { id, projectId, revision }: SavedBoard["view"],
  card: Task,
  position: { previousId: string | null; nextId: string | null },
  status: Task["status"]
) {
  const input = moveTaskRequestSchema.parse({
    taskRevision: card.revision,
    ...position,
    ...(status !== card.status && { status }),
  });
  const result = view.parse(
    await invoke("plugin:reader|move", {
      origin,
      owner,
      project: projectId,
      view: id,
      revision,
      task: card.id,
      ...input,
    })
  );
  if (
    result.projectId !== projectId ||
    result.id !== id ||
    BigInt(result.revision) <= BigInt(revision)
  )
    throw new Error();
  return result.revision;
}

export async function saveDates(
  { origin, owner }: Account,
  { id, projectId, revision }: SavedRoadmap["view"],
  row: Task,
  dates: Schedule
): Promise<Acknowledgement> {
  const input = roadmapDatesSchema.parse({
    taskRevision: row.revision,
    start: dates.start,
    end: dates.end,
  });
  const result = roadmapDatesSchema.parse(
    await invoke("plugin:reader|dates", {
      origin,
      owner,
      project: projectId,
      view: id,
      revision,
      task: row.id,
      ...input,
    })
  );
  if (
    BigInt(result.taskRevision) !== BigInt(row.revision) + 1n ||
    result.start !== input.start ||
    result.end !== input.end
  )
    throw new Error();
  return { id: row.id, viewRevision: revision, ...result };
}

const directoryPageSize = 100;

async function directoryPage<T extends { id: string }>(
  schema: z.ZodType<ListResponse<T>>,
  command: "goals" | "projects" | "planning_progress",
  args: { origin: string; owner: string; offset: number; archived?: true }
) {
  const page = schema.parse(await invoke(`plugin:reader|${command}`, args));
  if (!validPage(page, args.offset, directoryPageSize)) throw new Error();
  return page;
}

export function readProjects({ origin, owner }: Account, archived: boolean, signal: AbortSignal) {
  return collect(
    ({ offset }) =>
      directoryPage(projects, "projects", {
        origin,
        owner,
        offset,
        ...(archived && { archived }),
      }),
    signal
  );
}

/** Every goal and active project. Progress only decorates them, so it may be missing. */
export async function readDirectory(account: Account, signal: AbortSignal) {
  const { origin, owner } = account;
  const goalRows = await collect(
    ({ offset }) => directoryPage(goals, "goals", { origin, owner, offset }),
    signal
  );
  const projectRows = await readProjects(account, false, signal);
  const progress = await collect(
    ({ offset }) => directoryPage(progressRows, "planning_progress", { origin, owner, offset }),
    signal
  ).then(
    (rows) => new Map(rows.map((row) => [row.id, row])),
    (error: unknown) => {
      if (needsSession(error)) throw error;
      return undefined;
    }
  );
  return { goals: goalRows, projects: projectRows, progress };
}
export type Directory = Awaited<ReturnType<typeof readDirectory>>;

export async function readOpenTasks({ origin, owner }: Account, offset: number) {
  const page = plannedTasks.parse(
    await invoke("plugin:reader|open_tasks", { origin, owner, offset })
  );
  if (
    !validPage(page, offset) ||
    page.items.some(({ status, parentTaskId }) => status === "done" || parentTaskId !== null)
  )
    throw new Error();
  return page;
}

export const searchPageSize = 15;

export async function search(
  { origin, owner }: Account,
  term: string,
  offset: number
): Promise<ListResponse<SearchHitDto>> {
  const page = hits.parse(await invoke("plugin:reader|search", { origin, owner, term, offset }));
  if (!validPage(page, offset, searchPageSize)) throw new Error();
  return page;
}

type Scope = {
  offset: number;
  project?: string;
  projects?: string[];
  layout?: Layout;
  view?: string;
};

export async function read(
  account: Account,
  { offset, project, projects, layout, view }: Scope,
  signal: AbortSignal
) {
  const { origin, owner } = account;
  if (project && layout && view) return readView({ origin, owner, project }, layout, offset, view);
  if (!project && !projects)
    return { kind: "directory" as const, ...(await readDirectory(account, signal)) };
  const page = project
    ? {
        kind: "tasks" as const,
        project,
        ...tasks.parse(await invoke("plugin:reader|tasks", { origin, owner, project, offset })),
      }
    : {
        kind: "selection" as const,
        ...plannedTasks.parse(
          await invoke("plugin:reader|selected_tasks", { origin, owner, projects, offset })
        ),
      };
  if (!validPage(page, offset)) throw new Error();
  return page;
}

export type Creation =
  { kind: "Goal" } | { kind: "Project"; goalId?: string } | { kind: "Task"; project: string };

const createdGoal = goalSchema.pick({ id: true, title: true, revision: true }).strict();
const createdProject = z.strictObject({
  ...fields,
  goalId: goalSchema.shape.id.nullable(),
  revision: projectSchema.shape.revision,
  status: z.literal("open"),
});

export async function create(account: Account, target: Creation, title: string) {
  const { origin, owner } = account;
  const session = { origin, owner };
  if (target.kind === "Task") return createTask(account, target.project, title);
  if (target.kind === "Goal") {
    const input = createGoalRequestSchema.parse({ title });
    const result = createdGoal.parse(
      await invoke("plugin:reader|create_goal", { ...session, ...input })
    );
    if (result.title !== title) throw new Error();
    return result.id;
  }
  const { goalId } = target;
  const input = createProjectRequestSchema.parse({ title, ...(goalId && { goalId }) });
  const result = createdProject.parse(
    await invoke("plugin:reader|create_project", { ...session, ...input })
  );
  if (result.title !== title || result.end !== null || result.goalId !== (goalId ?? null))
    throw new Error();
  return result.id;
}

async function createTask({ origin, owner }: Account, project: string, title: string) {
  const input = createTaskRequestSchema.parse({ title });
  const created = task.parse(
    await invoke("plugin:reader|create", { origin, owner, project, ...input })
  );
  if (created.title !== title || created.status !== "todo" || created.end !== null)
    throw new Error();
  return created.id;
}

const timeLinks = z.strictObject({ links: z.array(taskiesTimeLinkSchema).max(32) });
export type AndroidTimeLink = z.infer<typeof taskiesTimeLinkSchema>;

export async function readTaskiesTimeLinks(
  { origin, owner }: Account,
  project: string,
  task: string
) {
  const page = timeLinks.parse(
    await invoke("plugin:reader|taskies_time_links", { origin, owner, project, task })
  );
  return page.links;
}

export async function readTaskiesTimeEntries(
  { origin, owner }: Account,
  project: string,
  task: string,
  { server, id }: AndroidTimeLink
) {
  const page = taskiesTimeEntriesSchema.parse(
    await invoke("plugin:reader|taskies_time_entries", {
      origin,
      owner,
      project,
      task,
      server,
      id,
    })
  );
  return page.entries;
}

export type EditTarget =
  | { kind: "Task"; project: string; initial: InitialTask; tableRevision?: string }
  | { kind: "Goal"; id: string }
  | { kind: "Project"; id: string };
// A search result opens before the app has read the task's dates.
type InitialTask = Pick<Task, "id" | "revision"> & Partial<Pick<Task, "end">>;

const entryDetails = goalSchema
  .pick({ id: true, revision: true, title: true, description: true })
  .strict();
type EntryDetails = z.infer<typeof entryDetails>;
export type Editable = EntryDetails & Partial<Pick<TaskDetails, "priority" | "status">>;
export type EditDraft = Omit<Editable, "id" | "revision">;

export async function editDetails(
  account: Account,
  target: EditTarget,
  current?: Editable,
  changes?: Partial<EditDraft>
): Promise<Editable> {
  if (target.kind === "Task")
    return taskDetails(account, target.project, current ?? target.initial, changes);

  const { origin, owner } = account;
  const { id } = target;
  const project = target.kind === "Project";
  const args = { origin, owner, entry: id };
  if (changes && !current) throw new Error();
  const schema = project ? patchProjectRequestSchema : patchGoalRequestSchema;
  const patch = changes ? schema.parse(changes) : undefined;
  const latest = entryDetails.parse(
    await invoke(project ? "plugin:reader|project_details" : "plugin:reader|goal_details", {
      ...args,
      ...(current && patch && { revision: current.revision, patch }),
    })
  );
  checkEdit(latest, id, current?.revision, changes);
  return latest;
}

function checkEdit(latest: Editable, id: string, revision?: string, changes?: Partial<EditDraft>) {
  if (latest.id !== id || (revision && BigInt(latest.revision) < BigInt(revision)))
    throw new Error();
  if (
    changes &&
    (latest.revision === revision ||
      detailFields.some(
        (field) => changes[field] !== undefined && changes[field] !== latest[field]
      ))
  ) {
    throw new Error();
  }
}

async function taskDetails(
  { origin, owner }: Account,
  project: string,
  current: Pick<Task, "id" | "revision">,
  changes?: Partial<Draft>
) {
  const args = { origin, owner, project, task: current.id };
  if (changes) patchTaskRequestSchema.parse(changes);
  const latest = details.parse(
    changes === undefined
      ? await invoke("plugin:reader|task", args)
      : await invoke("plugin:reader|patch", { ...args, revision: current.revision, patch: changes })
  );
  checkEdit(latest, current.id, current.revision, changes);
  return latest;
}

const receipt = z.strictObject({ handle: z.uuid(), preview: backupPreviewSchema });
export type Receipt = z.infer<typeof receipt>;

function protection(password?: string) {
  return password === undefined ? {} : backupPasswordRequestSchema.parse({ password });
}

export async function saveBackup(
  { origin, owner }: Account,
  selection: ExportRequest,
  password?: string
) {
  return z.strictObject({ omissions: backupPreviewSchema.shape.omissions }).parse(
    await invoke("plugin:reader|backup_save", {
      origin,
      owner,
      selection: exportRequestSchema.parse(selection),
      ...protection(password),
    })
  );
}

export async function previewBackup({ origin, owner }: Account, password?: string) {
  const response = await invoke("plugin:reader|backup_preview", {
    origin,
    owner,
    ...protection(password),
  });
  const result = receipt.safeParse(response);
  if (result.success) return result.data;
  const reference = receipt.pick({ handle: true }).strip().safeParse(response);
  if (reference.success) await discardBackup({ origin, owner }, reference.data.handle);
  throw new Error("Invalid preview");
}

export async function restoreBackup(
  { origin, owner }: Account,
  { handle, preview }: Receipt,
  action: "merge" | "replace",
  password?: string,
  reassign = false
) {
  if (action === "replace" && !preview.replacementToken)
    throw new Error("Missing replacement token");
  if (reassign && !preview.transferToken) throw new Error("Missing transfer token");
  const merged = backupPreviewSchema.parse(
    await invoke(
      action === "replace" ? "plugin:reader|backup_replace" : "plugin:reader|backup_merge",
      {
        ...(action === "replace" && { replacementToken: preview.replacementToken }),
        ...(reassign && { transferToken: preview.transferToken }),
        origin,
        owner,
        handle,
        ...protection(password),
      }
    )
  );
  checkRestore(merged, preview);
}

export async function discardBackup(
  { origin, owner }: Pick<Account, "origin" | "owner">,
  handle: string
) {
  await invoke("plugin:reader|backup_discard", { origin, owner, handle });
}

export function code(error: unknown) {
  return z.object({ code: z.string() }).safeParse(error).data?.code;
}

export function needsSession(error: unknown) {
  return ["DENIED", "LOCKED", "STALE", "STORAGE"].includes(code(error) ?? "");
}

export function message(error: unknown, passwordRecovery = false, administratorMfaReset = false) {
  if (error instanceof AuthError)
    return withPasswordRecovery(
      error.message,
      error.code === "INVALID_CREDENTIALS" && passwordRecovery
    );
  switch (code(error)) {
    case "ORIGIN":
      return "Use an HTTPS server address without a path, query or sign-in details.";
    case "SETUP":
      return "Finish setting up this server on the web first.";
    case "SIGN_IN_METHOD":
      return "This server has no sign-in method available on Android.";
    case "RECOVERY":
      return "Couldn’t open password recovery. Try again on the web.";
    case "OIDC":
      return "Couldn’t complete single sign-on. Try again.";
    case "PROVIDER_ACCOUNT":
      return "Choose the matching account on the provider’s sign-in page.";
    case "PROVIDER_LIMIT":
      return "This device has reached its limit for remembered accounts on this server.";
    case "PROVIDER_NAME":
      return "Choose a different name for this account on this device.";
    case "APPROVAL":
      return "Your account needs approval from a Milestones administrator.";
    case "CANCELLED":
      return "Sign-in cancelled.";
    case "MFA":
      return administratorMfaReset
        ? `This account needs a second step. Sign in on the web. ${messages.administratorMfaReset}`
        : "This account needs a second step. Sign in on the web.";
    case "CREDENTIALS":
      return withPasswordRecovery(messages.errors.INVALID_CREDENTIALS, passwordRecovery);
    case "RATE":
      return messages.errors.RATE_LIMITED;
    case "ACCOUNT_LOCKED":
      return withPasswordRecovery(messages.errors.ACCOUNT_LOCKED, passwordRecovery);
    case "DENIED":
      return "Your session ended. Sign in again.";
    default:
      return "Couldn’t open Milestones. Check the server address and connection, then try again.";
  }
}

const event = z.union([
  z.strictObject({
    generation: z.uuid(),
    cursor: z
      .string()
      .regex(/^(0|[1-9][0-9]{0,18})$/)
      .refine((value) => value.length < 19 || value <= "9223372036854775807"),
  }),
  z.strictObject({ generation: z.uuid(), code: z.enum(["DENIED", "RETRY"]) }),
]);

// Tauri retains mobile channel registrations. Bind once per WebView, even across sign-ins.
let binding: Promise<boolean> | undefined;
let receive: ((value: unknown) => void) | undefined;

async function bind() {
  try {
    const events = new Channel();
    events.onmessage = (value) => receive?.(value);
    await invoke("plugin:reader|bind", { events });
    return true;
  } catch {
    return false;
  }
}

export function watch(
  { origin, owner }: Account,
  changed: () => void,
  verify: () => void,
  unavailable: () => void
) {
  let generation: string | undefined;
  let previous: string | undefined;
  let delay = 1000;
  let retry: number | undefined;
  let deadline: number | undefined;
  let active = true;
  let started = 0;

  function stop() {
    window.clearTimeout(deadline);
    window.clearTimeout(retry);
    if (generation) void invoke("plugin:reader|stop", { generation }).catch(() => {});
    generation = undefined;
  }

  function ended(error: unknown) {
    window.clearTimeout(deadline);
    generation = undefined;
    if (needsSession(error)) {
      // A proxy can deny the stream while the account remains valid.
      active = false;
      unavailable();
      return verify();
    }
    if (Date.now() - started > 30000) delay = 1000;
    retry = window.setTimeout(start, delay);
    delay = Math.min(delay * 2, 30000);
  }

  async function start() {
    if (!active || generation || document.hidden || !navigator.onLine) return;
    window.clearTimeout(retry);
    const attempt = crypto.randomUUID();
    generation = attempt;
    started = Date.now();
    binding ??= bind();
    const bound = await binding;
    if (attempt !== generation) return;
    if (!bound) {
      generation = undefined;
      active = false;
      return unavailable();
    }
    try {
      await invoke("plugin:reader|watch", { origin, owner, generation });
      if (attempt !== generation) return;
      deadline = window.setTimeout(() => {
        stop();
        ended(undefined);
      }, 75000);
    } catch (error) {
      if (generation === attempt) ended(error);
    }
  }

  receive = (value) => {
    const data = event.safeParse(value).data;
    if (!data || data.generation !== generation || document.hidden) return;
    if ("code" in data) return ended(data);
    // The first observation fences a page read that may have started before subscription.
    if (previous !== data.cursor) {
      delay = 1000;
      previous = data.cursor;
      changed();
    }
  };
  void start();
  return () => {
    active = false;
    receive = undefined;
    stop();
  };
}
