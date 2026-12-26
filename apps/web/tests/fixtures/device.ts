import type { BrowserContext } from "@playwright/test";
import type { FromWorker, ToWorker } from "../../src/encryption/worker";

const fixtureHeader = "x-milestones-ui-test-device";

/** Exposes the existing Playwright handler data as replies from an unlocked test device. */
export async function mockedDevice(context: BrowserContext) {
  // A device request must never send readable records to an actual API in these tests.
  await context.route("**/web/api/v1/**", (route) => {
    const path = new URL(route.request().url()).pathname;
    const scopedChat = /^\/web\/api\/v1\/ai\/(?:goals|projects)\/.+\/chat$/.test(path);
    if (!scopedChat && route.request().headers()[fixtureHeader] !== "1") return route.fallback();
    if (["/web/api/v1/planning/open-tasks", "/web/api/v1/planning/progress"].includes(path)) {
      return route.fulfill({ json: { items: [], total: 0 } });
    }
    return route.fulfill({
      status: 404,
      json: { error: "No fixture for this request.", code: "ENTITY_NOT_FOUND" },
    });
  });
  await context.route("**/web/api/v1/changes", (route) =>
    route.fulfill({
      headers: { "X-Milestones-Owner": route.request().headers()["x-milestones-owner"] ?? "" },
      json: { data: { revision: "0" } },
    })
  );
  await context.route("**/web/api/v1/changes/stream", (route) =>
    route.fulfill({ contentType: "text/event-stream", body: "retry: 60000\n\n" })
  );
  await context.route("**/web/api/v1/ai/provider", (route) =>
    route.fulfill({ json: { data: null } })
  );
  // This fixture never instantiates the module. Avoid pulling real WASM into UI-only cases.
  await context.route("**/*.module.wasm", (route) =>
    route.fulfill({ contentType: "application/wasm", body: "" })
  );
  await context.addInitScript((fixtureHeader) => {
    const RealWorker = Worker;
    class DeviceWorker {
      onmessage?: (message: MessageEvent<FromWorker>) => void;
      private owner?: string;

      postMessage(message: ToWorker) {
        if (message.kind === "call") void this.answer(message);
      }

      terminate() {
        this.onmessage = undefined;
      }

      private async fetch(
        method: string,
        path: string,
        forwarded: [string, string][] = [],
        body?: BodyInit | null
      ) {
        if (this.owner === undefined || !path.startsWith("/api/v1/"))
          throw new Error("No unlocked test device for this request");
        const headers = new Headers(forwarded);
        headers.set(fixtureHeader, "1");
        headers.set("X-Milestones-Owner", this.owner);
        if (typeof body === "string") headers.set("Content-Type", "application/json");
        return fetch(`/web${path}`, { method, headers, body, credentials: "omit" });
      }

      private async exchange(response: Response) {
        let bytes = new Uint8Array(await response.arrayBuffer());
        if (!response.ok && response.status !== 304 && bytes.length === 0)
          bytes = new TextEncoder().encode(JSON.stringify({ error: "Request failed." }));
        return [response.status, JSON.stringify([...response.headers]), bytes];
      }

      private async reply(name: string, args: unknown[]) {
        switch (name) {
          case "open":
            this.owner = (args[0] as { id: string }).id;
            return;
          case "request": {
            const [method, path, headers, body] = args as [
              string,
              string,
              [string, string][],
              string?,
            ];
            return this.exchange(await this.fetch(method, path, headers, body));
          }
          case "upload": {
            const [path, file] = args as [string, File];
            const form = new FormData();
            form.set("file", file);
            return this.exchange(await this.fetch("POST", path, undefined, form));
          }
          case "download": {
            const response = await this.fetch("GET", String(args[0]));
            if (!response.ok) throw new Error("The fixture file is unavailable");
            const filename = response.headers
              .get("content-disposition")
              ?.match(/filename\*=UTF-8''(.*)/)?.[1];
            return [
              filename ? decodeURIComponent(filename) : "download",
              response.headers.get("content-type") ?? "application/octet-stream",
              new Uint8Array(await response.arrayBuffer()),
            ];
          }
          case "chat":
            // The UI fixtures assert which local scope and consent the page gives the device.
            // Reuse their mocked SSE replies, without preparing or sending real device context.
            return args;
          case "vault":
            return { slots: [{ kind: "server" }] };
          case "problems":
          case "retainedGoalAttachments":
            return [];
          case "load":
          case "sync":
          case "forgetMemory":
            return;
          default:
            throw new Error(`Unexpected test device call: ${name}`);
        }
      }

      private async answer({ id, name, args }: Extract<ToWorker, { kind: "call" }>) {
        const send = (data: FromWorker) => this.onmessage?.(new MessageEvent("message", { data }));
        if (name === "open" && sessionStorage.getItem("test-device-locked") === "1") {
          send({ kind: "failed", id, code: "ENCRYPTION_LOCKED", message: "Vault locked." });
          return;
        }
        try {
          send({ kind: "done", id, value: await this.reply(name, args) });
        } catch (error) {
          send({ kind: "failed", id, code: "OFFLINE", message: String(error) });
        }
      }
    }
    Object.defineProperty(globalThis, "Worker", {
      value: new Proxy(RealWorker, {
        construct(worker, args) {
          return args[1]?.name === "encryption"
            ? new DeviceWorker()
            : Reflect.construct(worker, args);
        },
      }),
    });
  }, fixtureHeader);
}
