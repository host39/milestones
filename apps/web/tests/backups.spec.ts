import { readFile } from "node:fs/promises";
import AxeBuilder from "@axe-core/playwright";
import { expect, type Page } from "@playwright/test";
import { test as base } from "./fixtures/test";

const date = "2026-03-25T00:00:00Z";
const user = {
  id: "01994860-38b2-7123-8316-78234be12230",
  username: "casey",
  displayName: "Casey Chen",
  role: "user",
  pending: false,
  disabled: false,
  createdAt: date,
  updatedAt: date,
};
const project = {
  id: "01994860-38b2-7123-8316-78234be12231",
  title: "Lisbon",
  archived: true,
  description: "",
  readme: "",
  status: "open",
  icon: "",
  color: null,
  start: null,
  end: null,
  goalId: null,
  revision: "1",
  createdAt: date,
  updatedAt: date,
};
const zip = Buffer.from([80, 75, 3, 4, 0, 254]);
const counts = {
  version: 1,
  createdAt: date,
  goals: 2,
  projects: 3,
  tasks: 42,
  subtasks: 5,
  attachments: 7,
};
const button = (page: Page, name: string) => page.getByRole("button", { name, exact: true });

type Call = { name: string; args: unknown[] };
type DeviceReply = { value: unknown } | { code: string; message: string };

const delivered = (value: unknown): DeviceReply => ({ value });
const refused = (code: string, message: string): DeviceReply => ({ code, message });
const written = (bytes = zip, omissions: string[] | null = null) => ({
  bytes: [...bytes],
  omissions,
});

const test = base.extend<{
  device: {
    calls: Call[];
    respond: (handler: (call: Call) => DeviceReply | Promise<DeviceReply>) => void;
  };
}>({
  device: async ({ page }, use) => {
    const calls: Call[] = [];
    let handler = ({ name }: Call): DeviceReply =>
      delivered(name === "backUp" ? written() : counts);
    await page.exposeFunction("backupFixture", async (name: string, args: unknown[]) => {
      const call = { name, args };
      calls.push(call);
      return handler(call);
    });
    await page.addInitScript(
      ({ project }) => {
        const RealWorker = Worker;
        const fixture = (
          globalThis as typeof globalThis & {
            backupFixture: (name: string, args: unknown[]) => Promise<DeviceReply>;
          }
        ).backupFixture;
        function planning(path: string) {
          const items = path.includes("archived=true") ? [project] : [];
          const body = path.endsWith("/shared")
            ? { data: { goals: [], projects: [], unavailable: [] } }
            : { items, total: items.length };
          return [200, "[]", new TextEncoder().encode(JSON.stringify(body))];
        }

        async function backup(name: string, args: unknown[]) {
          const file = args[0];
          const input =
            file instanceof File
              ? [
                  { name: file.name, contents: [...new Uint8Array(await file.arrayBuffer())] },
                  ...args.slice(1),
                ]
              : args;
          const response = await fixture(name, input);
          if ("code" in response || name !== "backUp") return response;
          const { bytes, omissions } = response.value as {
            bytes: number[];
            omissions: string[] | null;
          };
          return { value: { bytes: Uint8Array.from(bytes), omissions } };
        }

        async function respond(name: string, args: unknown[]): Promise<DeviceReply> {
          switch (name) {
            case "request":
              return { value: planning(String(args[1])) };
            case "previewBackup":
            case "restoreBackup":
            case "backUp":
              return backup(name, args);
            case "problems":
              return { value: [] };
            default:
              return { value: undefined };
          }
        }

        class BackupWorker {
          onmessage?: (message: MessageEvent) => void;

          postMessage(call: { id: number; name: string; args: unknown[] }) {
            void this.answer(call);
          }

          terminate() {
            this.onmessage = undefined;
          }

          private async answer({ id, name, args }: { id: number; name: string; args: unknown[] }) {
            const response = await respond(name, args);
            const kind = "code" in response ? "failed" : "done";
            this.onmessage?.(new MessageEvent("message", { data: { kind, id, ...response } }));
          }
        }
        Object.defineProperty(globalThis, "Worker", {
          value: new Proxy(RealWorker, {
            construct(worker, args) {
              return args[1]?.name === "encryption"
                ? new BackupWorker()
                : Reflect.construct(worker, args);
            },
          }),
        });
      },
      { project }
    );
    const readableRequests: string[] = [];
    page.on("request", (request) => {
      if (new URL(request.url()).pathname.includes("/api/v1/backups"))
        readableRequests.push(request.url());
    });
    await use({ calls, respond: (next) => (handler = next) });
    expect(readableRequests).toEqual([]);
  },
});

test.use({ deviceFixture: false });

test.beforeEach(async ({ page, device }) => {
  // Start the local engine for a signed-in account before opening Settings.
  expect(device.calls).toEqual([]);
  await page.route("**/web/api/auth/me", (route) => route.fulfill({ json: { data: user } }));
  await page.route("**/web/api/v1/changes/stream", (route) =>
    route.fulfill({ contentType: "text/event-stream", body: "retry: 60000\n\n" })
  );
  await page.route("**/web/api/v1/changes", (route) =>
    route.fulfill({ headers: { "X-Milestones-Owner": user.id }, json: { data: { revision: "0" } } })
  );
  await page.goto("/");
  await page.evaluate(() =>
    Object.defineProperty(window, "showSaveFilePicker", { configurable: true, value: undefined })
  );
  await button(page, "Casey Chen menu").click();
  await button(page, "Settings").click();
});

async function select(page: Page, name = "backup.zip") {
  await button(page, "Import Backup").click();
  await page.getByLabel("Backup File").setInputFiles({
    name,
    buffer: zip,
    mimeType: "application/octet-stream",
  });
}

async function prepare(page: Page, encrypted = false) {
  await button(page, "Download Backup").click();
  await button(page, "Next").click();
  if (!encrypted) await page.getByLabel("Encrypt Download").uncheck();
}

async function review(page: Page) {
  await select(page);
  await button(page, "Preview Backup").click();
  await expect(page.getByText("Backup Preview")).toBeVisible();
}

function pendingReply() {
  return Promise.withResolvers<DeviceReply>();
}

test("exports selected projects and attachment options on the device", async ({ page, device }) => {
  await button(page, "Download Backup").click();
  await page.getByLabel("Scope").selectOption("selected");
  await expect(button(page, "Next")).toBeDisabled();
  await page.getByLabel("Lisbon (Archived)").check();
  await page.getByLabel("Include Attachments").uncheck();
  await button(page, "Next").click();
  await page.getByLabel("Encrypt Download").uncheck();
  const download = page.waitForEvent("download");
  await button(page, "Download ZIP").click();
  const saved = await download;
  expect(saved.suggestedFilename()).toMatch(/^milestones-backup-\d{4}-\d{2}-\d{2}\.zip$/);
  expect(await readFile(await saved.path())).toEqual(zip);
  expect(device.calls[0].args[0]).toEqual({ projectIds: [project.id], includeAttachments: false });
});

test("reopening a cancelled export starts no work until a new explicit save", async ({
  page,
  device,
}) => {
  const pending = pendingReply();
  device.respond(() => pending.promise);
  await prepare(page);
  await button(page, "Download ZIP").click();
  await expect.poll(() => device.calls.length).toBe(1);
  await button(page, "Cancel").click();
  pending.resolve(delivered(written()));
  await button(page, "Download Backup").click();
  await expect(button(page, "Open Existing Backup")).toHaveCount(0);
  await button(page, "Next").click();
  await expect(page.getByText("Full Account", { exact: true })).toBeVisible();
  expect(device.calls).toHaveLength(1);
  await page.getByLabel("Encrypt Download").uncheck();
  const download = page.waitForEvent("download");
  await button(page, "Download ZIP").click();
  expect(await readFile(await (await download).path())).toEqual(zip);
  expect(device.calls).toHaveLength(2);
});

test("writes a protected archive only after matching passwords", async ({ page, device }) => {
  device.respond(() => delivered(written(Buffer.from("encrypted bytes"))));
  await page.evaluate(() => {
    Object.defineProperty(window, "showSaveFilePicker", {
      value: async ({ suggestedName }: { suggestedName: string }) => ({
        createWritable: async () =>
          new WritableStream({
            write(chunk) {
              document.body.dataset.download = new TextDecoder().decode(chunk);
            },
            close() {
              document.body.dataset.file = suggestedName;
            },
          }),
      }),
    });
  });
  await prepare(page, true);
  await expect(page.getByText(/lost password/)).toBeVisible();
  await page.getByLabel("Backup Password").fill("example key");
  await page.getByLabel("Confirm Password").fill("different");
  await expect(button(page, "Download Encrypted ZIP")).toBeDisabled();
  await page.getByLabel("Confirm Password").fill("example key");
  await button(page, "Download Encrypted ZIP").click();
  await expect(page.locator("body")).toHaveAttribute("data-file", /\.zip\.age$/);
  await expect(page.locator("body")).toHaveAttribute("data-download", "encrypted bytes");
  expect(device.calls[0].args[1]).toBe("example key");
});

test("a partial download identifies missing data after saving the archive", async ({
  page,
  device,
}) => {
  const omission = `Missing data from 1 view, first ID ${project.id}`;
  device.respond(() => delivered(written(zip, [omission])));
  await prepare(page);
  const download = page.waitForEvent("download");
  await button(page, "Download ZIP").click();
  expect(await readFile(await (await download).path())).toEqual(zip);
  const dialog = page.getByRole("dialog", { name: "Download Backup" });
  await expect(dialog.getByRole("alert")).toContainText("This backup is incomplete.");
  await expect(dialog.getByRole("alert").getByRole("listitem")).toHaveText(omission);
});

test("an oversized backup produces no download", async ({ page, device }) => {
  device.respond(() =>
    refused("BACKUP_TOO_LARGE", "This device can handle backups of up to 512 MiB.")
  );
  await prepare(page);
  await button(page, "Download ZIP").click();
  await expect(page.getByRole("alert").filter({ hasText: "512 MiB" })).toBeVisible();
  await expect(page.getByText("Backup sent to your browser.")).toHaveCount(0);
  expect(device.calls).toHaveLength(1);
});

test("previews the same ZIP before each explicit merge and reports conflicts", async ({
  page,
  device,
}) => {
  device.respond(({ name }) =>
    name === "previewBackup"
      ? delivered(counts)
      : refused(
          "BACKUP_CONFLICT",
          "The backup overlaps existing records. No records were imported."
        )
  );
  await page.setViewportSize({ width: 390, height: 844 });
  await review(page);
  await expect(page.getByText("Merge into @casey?", { exact: false })).toBeVisible();
  await expect(page.locator(".backup dd")).toHaveText(["3", "2", "42", "5", "7"]);
  expect((await new AxeBuilder({ page }).include(".dialog").analyze()).violations).toEqual([]);
  await button(page, "Cancel").click();
  expect(device.calls.map(({ name }) => name)).toEqual(["previewBackup"]);
  await review(page);
  await button(page, "Merge Backup").click();
  await expect(page.getByRole("alert")).toContainText("No records were imported");
  expect(device.calls.map(({ name }) => name)).toEqual([
    "previewBackup",
    "previewBackup",
    "restoreBackup",
  ]);
  expect(
    device.calls.every(
      ({ args }) =>
        JSON.stringify(args[0]) === JSON.stringify({ name: "backup.zip", contents: [...zip] })
    )
  ).toBe(true);
});

test("a transfer requires consent for the reviewed backup", async ({ page, device }) => {
  const transferToken = "a".repeat(64);
  device.respond(({ name }) =>
    delivered(name === "previewBackup" ? { ...counts, transferToken } : counts)
  );
  await review(page);
  const consent = page.getByLabel("Use new IDs only where another account already uses them");
  await expect(consent).not.toBeChecked();
  await consent.check();
  await expect(page.getByText(/excluded from assistants/)).toBeVisible();
  await button(page, "Cancel").click();
  await review(page);
  await expect(consent).not.toBeChecked();
  await consent.check();
  await button(page, "Confirm Transfer").click();
  await expect(page.getByText("Backup merged.")).toBeVisible();
  expect(device.calls[2].args[3]).toBe(transferToken);
  expect(device.calls[2].args[0]).toEqual({ name: "backup.zip", contents: [...zip] });
});

test("a password-protected backup is previewed and merged on the device", async ({
  page,
  device,
}) => {
  device.respond(({ args }) =>
    args[1] === "example key"
      ? delivered(counts)
      : refused(
          "BACKUP_DECRYPTION_FAILED",
          "The password is incorrect or the encrypted backup is damaged."
        )
  );
  await select(page, "personal.zip.age");
  await expect(button(page, "Preview Backup")).toBeDisabled();
  await page.getByLabel("Backup Password").fill("wrong");
  await button(page, "Preview Backup").click();
  await expect(page.getByRole("alert")).toContainText("password is incorrect");
  await expect(button(page, "Merge Backup")).toHaveCount(0);
  await page.getByLabel("Backup Password").fill("example key");
  await button(page, "Preview Backup").click();
  await expect(page.getByLabel("Backup Password")).toHaveCount(0);
  await button(page, "Merge Backup").click();
  await expect(page.getByText("Backup merged.")).toBeVisible();
  expect(device.calls.map(({ name }) => name)).toEqual([
    "previewBackup",
    "previewBackup",
    "restoreBackup",
  ]);
  expect(device.calls[2].args[0]).toEqual({ name: "personal.zip.age", contents: [...zip] });
});

test("losing a merge response requires a workspace check without an automatic retry", async ({
  page,
  device,
}) => {
  device.respond(({ name }) =>
    name === "previewBackup" ? delivered(counts) : refused("OFFLINE", "No response")
  );
  await review(page);
  await button(page, "Merge Backup").click();
  await expect(page.getByRole("alert")).toContainText("Check your workspace");
  await expect(button(page, "Merge Backup")).toHaveCount(0);
  expect(device.calls.filter(({ name }) => name === "restoreBackup")).toHaveLength(1);
});

test("offline mode discards the preview and removes backup access", async ({ page }) => {
  await review(page);
  await page.context().setOffline(true);
  await expect(button(page, "Merge Backup")).toHaveCount(0);
  await button(page, "Done").click();
  await expect(button(page, "Download Backup")).toHaveCount(0);
  await expect(button(page, "Import Backup")).toHaveCount(0);
});

test("reports unavailable attachment storage without retrying", async ({ page, device }) => {
  device.respond(() => refused("ATTACHMENTS_UNAVAILABLE", "Attachment storage is unavailable."));
  await prepare(page);
  await button(page, "Download ZIP").click();
  await expect(
    page.getByRole("alert").filter({ hasText: "Attachment storage is unavailable" })
  ).toBeVisible();
  expect(device.calls).toHaveLength(1);
});

test("an account switch after preview clears the dialog and checks the new session", async ({
  page,
  device,
}) => {
  await review(page);
  const next = {
    ...user,
    id: "01994860-38b2-7123-8316-78234be12236",
    username: "robin",
    displayName: "Robin Li",
  };
  await page.route("**/web/api/auth/me", (route) => route.fulfill({ json: { data: next } }));
  device.respond(() => refused("ACCOUNT_CHANGED", "Account changed"));
  await button(page, "Merge Backup").click();
  await expect(button(page, "Robin Li menu")).toBeVisible();
  await expect(page.getByRole("dialog")).toHaveCount(0);
});

test("stopping an in-flight merge never reports success or rollback", async ({ page, device }) => {
  const pending = pendingReply();
  device.respond(({ name }) => (name === "previewBackup" ? delivered(counts) : pending.promise));
  await review(page);
  await button(page, "Merge Backup").click();
  await expect.poll(() => device.calls.length).toBe(2);
  await button(page, "Stop Waiting").click();
  pending.resolve(delivered(counts));
  await expect(page.getByRole("alert")).toContainText("Couldn’t confirm the import");
  await expect(button(page, "Merge Backup")).toHaveCount(0);
});

test("a failed device file write never reports a completed download", async ({ page }) => {
  await page.evaluate(() => {
    Object.defineProperty(window, "showSaveFilePicker", {
      value: async () => ({
        createWritable: async () =>
          new WritableStream({
            write() {
              throw new DOMException("Device storage is full", "QuotaExceededError");
            },
            close() {
              document.body.dataset.file = "saved";
            },
          }),
      }),
    });
  });
  await prepare(page);
  await button(page, "Download ZIP").click();
  await expect(
    page.getByRole("alert").filter({ hasText: "Couldn’t complete the backup request" })
  ).toBeVisible();
  await expect(page.locator("body")).not.toHaveAttribute("data-file", "saved");
  await expect(page.getByText("Backup sent to your browser.")).toHaveCount(0);
});

test("malformed preview data cannot enable a merge", async ({ page, device }) => {
  device.respond(() => delivered({ ...counts, padding: " ".repeat(65_536) }));
  await select(page);
  await button(page, "Preview Backup").click();
  await expect(page.getByRole("alert")).toBeVisible();
  await expect(button(page, "Merge Backup")).toHaveCount(0);
});

test("incomplete backups identify omissions and allow only merging", async ({ page, device }) => {
  const missing = "1 missing (project), first ID 01994860-38b2-7123-8316-78234be12231";
  device.respond(() => delivered({ ...counts, omissions: [missing] }));
  await review(page);
  await expect(page.getByRole("alert")).toContainText(missing);
  await expect(page.getByLabel("Replace All Planning Data")).toHaveCount(0);
  await expect(button(page, "Merge Backup")).toBeVisible();
});

test("only a full preview and explicit confirmation can replace an account", async ({
  page,
  device,
}) => {
  const replacementToken = "f".repeat(64);
  device.respond(({ name }) =>
    delivered(name === "previewBackup" ? { ...counts, replacementToken } : counts)
  );
  await page.setViewportSize({ width: 390, height: 844 });
  await review(page);
  const choice = page.getByLabel("Replace All Planning Data");
  await expect(choice).not.toBeChecked();
  await choice.check();
  const warning = page.getByRole("alert");
  await expect(warning).toContainText("@casey");
  await expect(warning).toContainText(
    "comments, status updates, assignees, notifications and progress samples"
  );
  await expect(warning).toContainText("Shared access and invitations end");
  await expect(button(page, "Merge Backup")).toHaveCount(0);
  const confirm = page.getByLabel("Type REPLACE to confirm");
  const replace = button(page, "Replace Planning Data");
  await confirm.fill("replace");
  await expect(replace).toBeDisabled();
  await confirm.fill("REPLACE");
  await choice.uncheck();
  await choice.check();
  await expect(confirm).toHaveValue("");
  await expect(replace).toBeDisabled();
  expect(device.calls).toHaveLength(1);
  await confirm.fill("REPLACE");
  expect((await new AxeBuilder({ page }).include(".dialog").analyze()).violations).toEqual([]);
  await replace.click();
  await expect(page.getByText("Planning data replaced.")).toBeVisible();
  expect(device.calls[1].args[2]).toBe(replacementToken);
});
