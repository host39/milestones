import {
  listResponseSchema,
  patchTaskRequestSchema,
  projectSchema,
  taskSchema,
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
  "connect" | "restore" | "start" | "finish" | "projects" | "tasks" | "task" | "status" | "logout";
type Native = {
  __TAURI__: {
    core: {
      invoke: (command: "app_info" | `plugin:reader|${Command}`, args?: object) => Promise<unknown>;
    };
  };
};

const { invoke } = (globalThis as typeof globalThis & Native).__TAURI__.core;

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

export async function read({ origin, owner }: Account, offset: number, project?: string) {
  const args = { origin, owner, offset };
  const page = project
    ? {
        kind: "tasks" as const,
        project,
        ...tasks.parse(await invoke("plugin:reader|tasks", { ...args, project })),
      }
    : {
        kind: "projects" as const,
        ...projects.parse(await invoke("plugin:reader|projects", args)),
      };
  if (
    page.items.length !== Math.max(0, Math.min(20, page.total - offset)) ||
    new Set(page.items.map(({ id }) => id)).size !== page.items.length
  )
    throw new Error();
  return page;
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
