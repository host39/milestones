import { readFile } from "node:fs/promises";
import AxeBuilder from "@axe-core/playwright";
import { expect, type Page, type Route } from "@playwright/test";
import { test } from "./fixtures/test";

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
const root = "/web/api/v1/backups";
const zip = Buffer.from([80, 75, 3, 4, 0, 254]);
const ready = {
  id: "01994860-38b2-7123-8316-78234be12232",
  status: "ready",
  sizeBytes: zip.length,
  requestedAt: date,
  selectedProjects: null,
  includeAttachments: true,
};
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

function check(route: Route, method = "POST") {
  const request = route.request();
  expect(request.method()).toBe(method);
  expect(new URL(request.url()).search).toBe("");
  expect(request.headers()["x-milestones-owner"]).toBe(user.id);
  expect(request.headers()["x-milestones-csrf"]).toBe(method === "POST" ? "1" : undefined);
}

test.beforeEach(async ({ page }) => {
  await page.route("**/web/api/auth/me", (route) => route.fulfill({ json: { data: user } }));
  await page.route("**/web/api/v1/changes/stream", (route) =>
    route.fulfill({ contentType: "text/event-stream", body: "retry: 60000\n\n" })
  );
  await page.route("**/web/api/v1/**?*", (route) => {
    const items = route.request().url().includes("archived=true") ? [project] : [];
    return route.fulfill({
      headers: { "X-Milestones-Owner": user.id },
      json: { items, total: items.length },
    });
  });
  await page.goto("/");
  await button(page, "Casey Chen menu").click();
  await button(page, "Settings").click();
});

async function select(page: Page, name = "backup.zip") {
  await button(page, "Import Backup").click();
  await page
    .getByLabel("Backup File")
    .setInputFiles({ name, buffer: zip, mimeType: "application/octet-stream" });
}

async function prepare(page: Page, sizeBytes = zip.length) {
  await page.route(root, (route) => {
    check(route);
    expect(route.request().postDataJSON()).toEqual({ includeAttachments: true });
    return route.fulfill({ status: 202, json: { data: { ...ready, sizeBytes } } });
  });
  await button(page, "Download Backup").click();
  await button(page, "Prepare Backup").click();
  await expect(page.getByText(/Backup ready/)).toBeVisible();
}

test("prepares selected projects, waits for readiness and downloads the ZIP", async ({ page }) => {
  const selected = { ...ready, selectedProjects: 1, includeAttachments: false };
  await page.evaluate(() =>
    Object.defineProperty(window, "showSaveFilePicker", { value: undefined })
  );
  await page.route(root, (route) => {
    check(route);
    expect(route.request().postDataJSON()).toEqual({
      projectIds: [project.id],
      includeAttachments: false,
    });
    return route.fulfill({
      status: 202,
      json: { data: { ...selected, status: "queued", sizeBytes: null } },
    });
  });
  await page.route(`${root}/${ready.id}`, (route) => {
    check(route, "GET");
    return route.fulfill({ json: { data: selected } });
  });
  await page.route(`${root}/${ready.id}/download`, (route) => {
    check(route, "GET");
    return route.fulfill({ contentType: "application/zip", body: zip });
  });
  await button(page, "Download Backup").click();
  await page.getByLabel("Scope").selectOption("selected");
  await expect(button(page, "Prepare Backup")).toBeDisabled();
  await page.getByLabel("Lisbon (Archived)").check();
  await page.getByLabel("Include Attachments").uncheck();
  await expect(
    page.getByText(
      /unencrypted ZIP replaces the previous backup on the server, even for selected projects/
    )
  ).toBeVisible();
  await button(page, "Prepare Backup").click();
  await expect(page.getByText("Preparing backup…")).toBeVisible();
  const download = page.waitForEvent("download");
  await button(page, "Download ZIP").click();
  const saved = await download;
  expect(saved.suggestedFilename()).toMatch(/^milestones-backup-\d{4}-\d{2}-\d{2}\.zip$/);
  expect(await readFile(await saved.path())).toEqual(zip);
});

test("reopens a running export after stopping without starting another job", async ({ page }) => {
  let starts = 0;
  let reopened = false;
  const started = { ...ready, status: "queued", sizeBytes: null };
  await page.route(root, (route) => {
    check(route);
    starts++;
    return route.fulfill({ status: 202, json: { data: started } });
  });
  await page.route(`${root}/current`, (route) => {
    check(route, "GET");
    reopened = true;
    return route.fulfill({ json: { data: started } });
  });
  await page.route(`${root}/${ready.id}`, (route) => {
    check(route, "GET");
    return route.fulfill({ json: { data: reopened ? ready : started } });
  });
  await button(page, "Download Backup").click();
  await button(page, "Prepare Backup").click();
  await expect.poll(() => starts).toBe(1);
  await button(page, "Stop Waiting").click();
  await button(page, "Download Backup").click();
  await button(page, "Open Existing Backup").click();
  await expect(button(page, "Download ZIP")).toBeVisible({ timeout: 10_000 });
  await expect(page.getByText("Full Account", { exact: true })).toBeVisible();
  await expect(page.getByText("Included", { exact: true })).toBeVisible();
  await expect(page.locator("time")).toHaveAttribute("datetime", date);
  expect(starts).toBe(1);
});

test("streams an encrypted download only after matching passwords", async ({ page }) => {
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
  await page.route(`${root}/${ready.id}/download`, (route) => {
    check(route);
    expect(route.request().postDataJSON()).toEqual({ password: "example key" });
    return route.fulfill({ contentType: "application/octet-stream", body: "encrypted bytes" });
  });
  await prepare(page);
  await page.getByLabel("Encrypt Download").check();
  await expect(page.getByText(/server uses your password to encrypt/)).toBeVisible();
  await expect(page.getByText(/lost password/)).toBeVisible();
  await page.getByLabel("Backup Password").fill("example key");
  await page.getByLabel("Confirm Password").fill("different");
  await expect(button(page, "Download Encrypted ZIP")).toBeDisabled();
  await page.getByLabel("Confirm Password").fill("example key");
  await button(page, "Download Encrypted ZIP").click();
  await expect(page.locator("body")).toHaveAttribute("data-file", /\.zip\.age$/);
  await expect(page.locator("body")).toHaveAttribute("data-download", "encrypted bytes");
});

test("refuses oversized downloads before fetching on browsers without streaming saves", async ({
  page,
}) => {
  await page.evaluate(() =>
    Object.defineProperty(window, "showSaveFilePicker", { value: undefined })
  );
  await page.route(`${root}/${ready.id}/download`, () => {
    throw new Error("Oversized download requested");
  });
  await prepare(page, 1024 ** 3);
  await button(page, "Download ZIP").click();
  await expect(page.getByRole("alert")).toContainText("64 MiB");
});

test("previews the same ZIP before each explicit merge and reports conflicts", async ({ page }) => {
  const actions: string[] = [];
  await page.route(`${root}/*`, (route) => {
    check(route);
    const request = route.request();
    expect(request.headers()["content-type"]).toBe("application/zip");
    expect(request.postDataBuffer()).toEqual(zip);
    const path = new URL(request.url()).pathname;
    actions.push(path);
    if (path.endsWith("/merge"))
      return route.fulfill({ status: 409, json: { code: "BACKUP_CONFLICT", error: "Conflict" } });
    return route.fulfill({ json: { data: counts } });
  });
  await page.setViewportSize({ width: 390, height: 844 });
  await select(page);
  await button(page, "Preview Backup").click();
  await expect(page.getByText("Merge into @casey?", { exact: false })).toBeVisible();
  await expect(page.locator(".backup dd")).toHaveText(["3", "2", "42", "5", "7"]);
  expect((await new AxeBuilder({ page }).include(".dialog").analyze()).violations).toEqual([]);
  await button(page, "Cancel").click();
  expect(actions).toEqual([`${root}/preview`]);
  await select(page);
  await button(page, "Preview Backup").click();
  await button(page, "Merge Backup").click();
  await expect(page.getByRole("alert")).toContainText("Nothing was imported");
  expect(actions).toEqual([`${root}/preview`, `${root}/preview`, `${root}/merge`]);
});

test("a transfer requires consent for the selected backup and keeps the original ZIP", async ({
  page,
}) => {
  const actions: string[] = [];
  await page.route(`${root}/**`, (route) => {
    const request = route.request();
    const url = new URL(request.url());
    expect(request.headers()["x-milestones-owner"]).toBe(user.id);
    expect(request.postDataBuffer()).toEqual(zip);
    actions.push(url.pathname + url.search);
    return route.fulfill({ json: { data: counts } });
  });
  await select(page);
  await button(page, "Preview Backup").click();
  const consent = page.getByLabel("Use new IDs only where another account already uses them");
  await expect(consent).not.toBeChecked();
  await consent.check();
  await expect(page.getByText(/excluded from assistants/)).toBeVisible();
  await button(page, "Cancel").click();
  await select(page);
  await button(page, "Preview Backup").click();
  await expect(consent).not.toBeChecked();
  await consent.check();
  await button(page, "Confirm Transfer").click();
  await expect(page.getByText("Backup merged.")).toBeVisible();
  expect(actions).toEqual([`${root}/preview`, `${root}/preview`, `${root}/merge?reassign=foreign`]);
});

test("an encrypted preview needs the right password and merges the confirmed file once", async ({
  page,
}) => {
  const actions: string[] = [];
  await page.route(`${root}/*/encrypted`, async (route) => {
    check(route);
    const request = route.request();
    const form = await new Response(request.postDataBuffer(), {
      headers: { "Content-Type": request.headers()["content-type"] },
    }).formData();
    expect([...form.keys()]).toEqual(["password", "file"]);
    const file = form.get("file");
    if (!(file instanceof File)) throw new Error("Missing file");
    expect(file.name).toBe("backup.zip.age");
    expect(Buffer.from(await file.arrayBuffer())).toEqual(zip);
    actions.push(new URL(request.url()).pathname);
    if (form.get("password") !== "example key")
      return route.fulfill({
        status: 400,
        json: { code: "BACKUP_DECRYPTION_FAILED", error: "Unreadable" },
      });
    return route.fulfill({ json: { data: counts } });
  });
  await select(page, "personal.zip.age");
  await expect(page.getByText(/server uses your password to decrypt/)).toBeVisible();
  await expect(button(page, "Preview Backup")).toBeDisabled();
  await page.getByLabel("Backup Password").fill("wrong");
  await button(page, "Preview Backup").click();
  await expect(page.getByRole("alert")).toContainText("password is incorrect");
  await expect(button(page, "Merge Backup")).toHaveCount(0);
  await page.getByLabel("Backup Password").fill("example key");
  await button(page, "Preview Backup").click();
  await expect(button(page, "Merge Backup")).toBeVisible();
  await expect(page.getByLabel("Backup Password")).toHaveCount(0);
  const refresh = page.waitForRequest("**/web/api/v1/goals?*");
  await button(page, "Merge Backup").click();
  await expect(page.getByText("Backup merged.")).toBeVisible();
  await refresh;
  expect(actions).toEqual([
    `${root}/preview/encrypted`,
    `${root}/preview/encrypted`,
    `${root}/merge/encrypted`,
  ]);
});

test("losing a merge response requires a workspace check without an automatic retry", async ({
  page,
}) => {
  await page.route(`${root}/preview`, (route) => route.fulfill({ json: { data: counts } }));
  let attempts = 0;
  await page.route(`${root}/merge`, (route) => {
    attempts++;
    return route.abort();
  });
  await select(page);
  await button(page, "Preview Backup").click();
  await button(page, "Merge Backup").click();
  await expect(page.getByRole("alert")).toContainText("Check your workspace");
  await expect(button(page, "Merge Backup")).toHaveCount(0);
  expect(attempts).toBe(1);
});

test("offline mode discards the preview and removes backup access", async ({ page }) => {
  await page.route(`${root}/preview`, (route) => route.fulfill({ json: { data: counts } }));
  await select(page);
  await button(page, "Preview Backup").click();
  await expect(button(page, "Merge Backup")).toBeVisible();
  await page.context().setOffline(true);
  await expect(button(page, "Merge Backup")).toHaveCount(0);
  await button(page, "Done").click();
  await expect(button(page, "Download Backup")).toHaveCount(0);
  await expect(button(page, "Import Backup")).toHaveCount(0);
});

test("handles disabled storage without retrying", async ({ page }) => {
  await page.route(root, (route) =>
    route.fulfill({ status: 503, json: { code: "BACKUPS_UNAVAILABLE", error: "Unavailable" } })
  );
  await button(page, "Download Backup").click();
  await button(page, "Prepare Backup").click();
  await expect(page.getByRole("alert")).toContainText("Backup storage is unavailable");
  await expect(button(page, "Prepare Backup")).toHaveCount(0);
});

test("an account switch after preview clears the dialog and checks the new session", async ({
  page,
}) => {
  await page.route(`${root}/preview`, (route) => route.fulfill({ json: { data: counts } }));
  await select(page);
  await button(page, "Preview Backup").click();
  await expect(button(page, "Merge Backup")).toBeVisible();
  const next = {
    ...user,
    id: "01994860-38b2-7123-8316-78234be12236",
    username: "robin",
    displayName: "Robin Li",
  };
  await page.route("**/web/api/auth/me", (route) => route.fulfill({ json: { data: next } }));
  await page.route("**/web/api/v1/**?*", (route) =>
    route.fulfill({ headers: { "X-Milestones-Owner": next.id }, json: { items: [], total: 0 } })
  );
  await page.route(`${root}/merge`, (route) => {
    check(route);
    return route.fulfill({
      status: 412,
      json: { code: "ACCOUNT_CHANGED", error: "Account changed" },
    });
  });
  await button(page, "Merge Backup").click();
  await expect(button(page, "Robin Li menu")).toBeVisible();
  await expect(page.getByRole("dialog")).toHaveCount(0);
});

test("stopping an in-flight merge never reports success or rollback", async ({ page }) => {
  await page.route(`${root}/preview`, (route) => route.fulfill({ json: { data: counts } }));
  const pending = Promise.withResolvers<void>();
  await page.route(`${root}/merge`, async (route) => {
    await pending.promise;
    await route.fulfill({ json: { data: counts } });
  });
  await select(page);
  await button(page, "Preview Backup").click();
  const sent = page.waitForRequest(`${root}/merge`);
  await button(page, "Merge Backup").click();
  await sent;
  await button(page, "Stop Waiting").click();
  pending.resolve();
  await expect(page.getByRole("alert")).toContainText("Couldn’t confirm the import");
  await expect(button(page, "Merge Backup")).toHaveCount(0);
});

test("a truncated ZIP aborts the writable file", async ({ page }) => {
  await page.evaluate(() => {
    Object.defineProperty(window, "showSaveFilePicker", {
      value: async () => ({
        createWritable: async () =>
          new WritableStream({
            abort() {
              document.body.dataset.file = "aborted";
            },
            close() {
              document.body.dataset.file = "saved";
            },
          }),
      }),
    });
  });
  await page.route(`${root}/${ready.id}/download`, (route) =>
    route.fulfill({ contentType: "application/zip", body: zip.subarray(1) })
  );
  await prepare(page);
  await button(page, "Download ZIP").click();
  await expect(page.getByRole("alert")).toBeVisible();
  await expect(page.locator("body")).toHaveAttribute("data-file", "aborted");
});

test("oversized preview metadata cannot enable a merge", async ({ page }) => {
  await page.route(`${root}/preview`, (route) =>
    route.fulfill({ json: { data: counts, padding: " ".repeat(65536) } })
  );
  await select(page);
  await button(page, "Preview Backup").click();
  await expect(page.getByRole("alert")).toBeVisible();
  await expect(button(page, "Merge Backup")).toHaveCount(0);
});

test("incomplete backups identify omissions and allow only merging", async ({ page }) => {
  const missing = "1 missing (project), first ID 01994860-38b2-7123-8316-78234be12231";
  await page.route(`${root}/preview`, (route) =>
    route.fulfill({ json: { data: { ...counts, omissions: [missing] } } })
  );
  await select(page);
  await button(page, "Preview Backup").click();
  await expect(page.getByRole("alert")).toContainText(missing);
  await expect(page.getByLabel("Replace All Planning Data")).toHaveCount(0);
  await expect(button(page, "Merge Backup")).toBeVisible();
});

test("only a full preview and explicit confirmation can replace an account", async ({ page }) => {
  const replacementToken = "f".repeat(64);
  await page.route(`${root}/preview`, (route) =>
    route.fulfill({ json: { data: { ...counts, replacementToken } } })
  );
  let requests = 0;
  await page.route(`${root}/replace`, (route) => {
    check(route);
    expect(route.request().headers()["if-match"]).toBe(`"REPLACE-${replacementToken}"`);
    expect(route.request().postDataBuffer()).toEqual(zip);
    requests++;
    return route.fulfill({ json: { data: counts } });
  });
  await page.setViewportSize({ width: 390, height: 844 });
  await select(page);
  await button(page, "Preview Backup").click();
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
  expect(requests).toBe(0);
  await confirm.fill("REPLACE");
  expect((await new AxeBuilder({ page }).include(".dialog").analyze()).violations).toEqual([]);
  await replace.click();
  await expect(page.getByText("Planning data replaced.")).toBeVisible();
  expect(requests).toBe(1);
});
