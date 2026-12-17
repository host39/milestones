import {
  goalSchema,
  listResponseSchema,
  moveTaskRequestSchema,
  patchTaskRequestSchema,
  projectSchema,
  taskSchema,
  viewSchema,
  wipStatusSchema,
} from "@milestones/contracts";
import {
  opaqueLoginFinishRequestSchema,
  opaqueLoginStartRequestSchema,
  opaqueLoginStartResponseSchema,
  userResponseSchema,
} from "@rsauth/contracts";
import { AuthError } from "@web/auth/api";
import { messages } from "@web/auth/messages";
import { openWorker } from "@web/auth/password";
import { z } from "zod";

type Command =
  | "connect"
  | "restore"
  | "start"
  | "finish"
  | "goals"
  | "projects"
  | "tasks"
  | "task"
  | "status"
  | "create"
  | "boards"
  | "board"
  | "move"
  | "bind"
  | "watch"
  | "stop"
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

const guest = z.strictObject({ origin: z.string().optional(), localOnly: z.boolean().optional() });
const account = z.strictObject({
  origin: z.string(),
  owner: userResponseSchema.shape.id,
  displayName: userResponseSchema.shape.displayName,
  expires: z.int().positive(),
});
export type Account = z.infer<typeof account>;
export type Connection = Account | z.infer<typeof guest>;

export async function restore() {
  z.object({ platform: z.literal("android") }).parse(await invoke("app_info"));
  return z.union([guest, account]).parse(await invoke("plugin:reader|restore"));
}

export async function connect(origin: string) {
  return guest.parse(await invoke("plugin:reader|connect", { origin }));
}

export async function logout() {
  return guest.parse(await invoke("plugin:reader|logout"));
}

export async function signIn(origin: string, username: string, password: string) {
  const { ask, close } = openWorker();
  try {
    const credentialRequest = await ask({ kind: "login", password });
    const start = opaqueLoginStartRequestSchema.parse({ username, credentialRequest });
    const { login, credentialResponse } = opaqueLoginStartResponseSchema
      .strict()
      .parse(await invoke("plugin:reader|start", { origin, ...start }));
    const credentialFinalization = await ask({ kind: "finish", response: credentialResponse });
    const finish = opaqueLoginFinishRequestSchema.parse({ login, credentialFinalization });
    return account.parse(await invoke("plugin:reader|finish", { origin, ...finish }));
  } finally {
    close();
  }
}

const goals = listResponseSchema(goalSchema.pick({ id: true, title: true }).strict());
const fields = {
  id: projectSchema.shape.id,
  title: projectSchema.shape.title,
  end: projectSchema.shape.end,
};
const projects = listResponseSchema(
  z.strictObject({ ...fields, status: projectSchema.shape.status })
);
const task = z.strictObject({
  ...fields,
  status: taskSchema.shape.status,
  revision: taskSchema.shape.revision,
});
export type Task = z.infer<typeof task>;
const tasks = listResponseSchema(task);

const summary = viewSchema.pick({ id: true, projectId: true, title: true }).strict();
const boards = z.strictObject({ items: z.array(summary).max(100) });
const view = summary.extend({ revision: viewSchema.shape.revision });
const board = z.strictObject({
  view,
  items: z.array(task).max(100),
  limits: z.array(wipStatusSchema).max(3),
});
export type SavedBoard = z.infer<typeof board>;

async function readBoard(origin: string, owner: string, project: string, selected: true | string) {
  const args = { origin, owner, project };
  if (selected === true) {
    const { items } = boards.parse(await invoke("plugin:reader|boards", args));
    if (
      items.some((row) => row.projectId !== project) ||
      new Set(items.map((row) => row.id)).size !== items.length
    )
      throw new Error();
    return { kind: "boards" as const, items, total: items.length };
  }
  const result = board.parse(await invoke("plugin:reader|board", { ...args, view: selected }));
  const { items, limits, view } = result;
  if (
    view.projectId !== project ||
    view.id !== selected ||
    new Set(items.map((row) => row.id)).size !== items.length
  )
    throw new Error();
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
  return { kind: "board" as const, ...result, total: items.length };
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

type Scope = {
  offset: number;
  project?: string;
  goal?: string;
  goals?: boolean;
  board?: true | string;
};

export async function read(
  { origin, owner }: Account,
  { offset, project, goal, goals: directory, board }: Scope
) {
  if (project && board) return readBoard(origin, owner, project, board);
  const args = { origin, owner, offset };
  const page = project
    ? {
        kind: "tasks" as const,
        project,
        ...tasks.parse(await invoke("plugin:reader|tasks", { ...args, project })),
      }
    : directory
      ? { kind: "goals" as const, ...goals.parse(await invoke("plugin:reader|goals", args)) }
      : {
          kind: "projects" as const,
          ...projects.parse(
            await invoke("plugin:reader|projects", goal ? { ...args, goal } : args)
          ),
        };
  if (
    page.items.length !== Math.max(0, Math.min(20, page.total - offset)) ||
    new Set(page.items.map(({ id }) => id)).size !== page.items.length
  )
    throw new Error();
  return page;
}

export async function createTask({ origin, owner }: Account, project: string, title: string) {
  const created = task.parse(
    await invoke("plugin:reader|create", { origin, owner, project, title })
  );
  if (created.title !== title || created.status !== "todo" || created.end !== null)
    throw new Error();
  return created;
}

export async function taskDetails(
  { origin, owner }: Account,
  project: string,
  current: Task,
  status?: Task["status"]
) {
  const args = { origin, owner, project, task: current.id };
  const result =
    status === undefined
      ? await invoke("plugin:reader|task", args)
      : await invoke("plugin:reader|status", {
          ...args,
          revision: current.revision,
          ...patchTaskRequestSchema.parse({ status }),
        });
  const latest = task.parse(result);
  if (
    latest.id !== current.id ||
    BigInt(latest.revision) < BigInt(current.revision) ||
    (status !== undefined && (latest.status !== status || latest.revision === current.revision))
  )
    throw new Error();
  return latest;
}

export function code(error: unknown) {
  return z.object({ code: z.string() }).safeParse(error).data?.code;
}

export function needsSession(error: unknown) {
  return ["DENIED", "STALE", "STORAGE"].includes(code(error) ?? "");
}

export function message(error: unknown) {
  if (error instanceof AuthError) return error.message;
  switch (code(error)) {
    case "ORIGIN":
      return "Use an HTTPS server address without a path, query or sign-in details.";
    case "SETUP":
      return "Finish setting up this server on the web first.";
    case "PASSWORD":
      return "This app supports password sign-in only. Use the web for single sign-on.";
    case "MFA":
      return "This account needs a second step. Sign in on the web.";
    case "CREDENTIALS":
      return messages.errors.INVALID_CREDENTIALS;
    case "RATE":
      return messages.errors.RATE_LIMITED;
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
  window.addEventListener("offline", stop);
  window.addEventListener("online", start);
  void start();
  return () => {
    active = false;
    receive = undefined;
    window.removeEventListener("offline", stop);
    window.removeEventListener("online", start);
    stop();
  };
}
