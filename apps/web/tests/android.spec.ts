import AxeBuilder from "@axe-core/playwright";
import type { ProjectDto, TaskDto } from "@milestones/contracts";
import { expect, type Page, test } from "@playwright/test";
import { client, ready, server } from "@serenity-kit/opaque";

const origin = "https://planner.example.com";
const username = "planner";
const password = "test planner password";
const owner = "01994860-38b2-7123-8316-78234be12230";
const account = { origin, owner, displayName: "Casey Chen", expires: Date.now() + 600000 };
type Fields = "id" | "title" | "status" | "end";
const project: Pick<ProjectDto, Fields> = {
  id: "01994860-38b2-7123-8316-78234be12231",
  title: "Lisbon",
  status: "open",
  end: null,
};
const task: Pick<TaskDto, Fields | "revision"> = {
  id: "01994860-38b2-7123-8316-78234be12232",
  title: "Book the train",
  revision: "9007199254740993",
  status: "inProgress",
  end: "2030-10-10",
};

// A simulated Android bridge exercises the production UI and OPAQUE worker, not a device.
async function bridge(page: Page, invoke: (name: string, args: Record<string, string>) => unknown) {
  await page.setViewportSize({ width: 360, height: 740 });
  await page.exposeFunction("reader", invoke);
  await page.addInitScript(() => {
    const core = {
      async invoke(name: string, args: object) {
        if (name === "app_info") return { platform: "android" };
        const { reader } = window as Window &
          typeof globalThis & {
            reader: (name: string, args: object) => Promise<{ code?: string }>;
          };
        const result = await reader(name, args);
        if (result.code) throw result;
        return result;
      },
    };
    Object.assign(window, { isTauri: true, __TAURI__: { core } });
  });
}

test("Android signs in with the password worker and reads projects and tasks only over IPC", async ({
  page,
}) => {
  await ready;
  const serverSetup = server.createSetup();
  const registration = client.startRegistration({ password });
  const { registrationRecord } = client.finishRegistration({
    ...server.createRegistrationResponse({
      serverSetup,
      userIdentifier: username,
      registrationRequest: registration.registrationRequest,
    }),
    clientRegistrationState: registration.clientRegistrationState,
    password,
  });
  const failures: string[] = [];
  page.on("request", (request) => {
    if (new URL(request.url()).pathname.includes("/api/")) failures.push(request.url());
  });
  let serverLoginState = "";
  let signedIn = false;
  let guest: { origin?: string } = {};
  let mfa = true;
  await bridge(page, (name, args) => {
    expect(JSON.stringify(args ?? {})).not.toContain(password);
    switch (name) {
      case "plugin:reader|restore":
        return signedIn ? account : guest;
      case "plugin:reader|connect":
        if (args.origin !== origin) return { code: "ORIGIN" };
        guest = { origin };
        return { origin };
      case "plugin:reader|start": {
        expect(args).toEqual({ origin, username, credentialRequest: expect.any(String) });
        const login = server.startLogin({
          serverSetup,
          userIdentifier: username,
          registrationRecord,
          startLoginRequest: args.credentialRequest,
        });
        serverLoginState = login.serverLoginState;
        return {
          login: "step",
          credentialResponse: login.loginResponse,
          expiresAt: new Date(Date.now() + 30000).toISOString(),
        };
      }
      case "plugin:reader|finish":
        expect(args).toEqual({ origin, login: "step", credentialFinalization: expect.any(String) });
        expect(
          server.finishLogin({ serverLoginState, finishLoginRequest: args.credentialFinalization })
            .sessionKey
        ).toBeTruthy();
        if (mfa) return { code: "MFA", message: "private details" };
        signedIn = true;
        return account;
      case "plugin:reader|projects":
        expect(signedIn).toBe(true);
        expect(args).toEqual({ origin, owner, offset: 0 });
        return { items: [project], total: 1 };
      case "plugin:reader|tasks":
        expect(args).toEqual({ origin, owner, project: project.id, offset: 0 });
        return { items: [task], total: 1 };
      case "plugin:reader|logout":
        signedIn = false;
        return { origin, localOnly: true };
      default:
        throw new Error(name);
    }
  });
  await page.goto("/");
  const connect = page.getByRole("button", { name: "Connect to Server" });
  await page.getByLabel("Server URL").fill("http://server.invalid");
  await connect.click();
  await expect(page.getByRole("alert")).toContainText("HTTPS");
  await page.getByLabel("Server URL").fill(origin);
  await connect.click();
  const login = async () => {
    await page.getByLabel("Username").fill(username);
    await page.getByLabel("Password").fill(password);
    await page.getByRole("button", { name: "Sign In" }).click();
  };
  await login();
  await expect(page.getByRole("alert")).toContainText("second step");
  await expect(page.getByText("private details")).toHaveCount(0);
  mfa = false;
  await login();
  const card = page.getByRole("button", { name: /Lisbon/ });
  await expect(card).toBeVisible();
  await page.reload();
  await card.click();
  await expect(page.getByRole("heading", { name: task.title })).toBeVisible();
  await expect(page.getByText("In Progress")).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
  await page.getByRole("button", { name: "Sign Out" }).click();
  await expect(page.getByRole("alert")).toContainText("on this device");
  await page.reload();
  await expect(page.getByLabel("Password")).toBeVisible();
  expect(failures).toEqual([]);
});

test("Android drops denied data and ignores a late task page after sign-out", async ({ page }) => {
  let signedIn = true;
  let denied = true;
  const delayed = Promise.withResolvers<void>();
  await bridge(page, async (name) => {
    switch (name) {
      case "plugin:reader|restore":
        return signedIn ? account : { origin };
      case "plugin:reader|projects":
        return { items: [project], total: 1 };
      case "plugin:reader|tasks":
        if (denied) {
          signedIn = false;
          return { code: "DENIED" };
        }
        await delayed.promise;
        return { items: [task], total: 1 };
      case "plugin:reader|logout":
        signedIn = false;
        return { origin };
      default:
        throw new Error(name);
    }
  });
  await page.goto("/");
  const card = page.getByRole("button", { name: /Lisbon/ });
  await card.click();
  await expect(page.getByLabel("Password")).toBeVisible();
  await expect(page.getByText(account.displayName)).toHaveCount(0);
  denied = false;
  signedIn = true;
  await page.reload();
  await card.click();
  await expect(page.getByRole("status")).toContainText("Loading");
  await page.getByRole("button", { name: "Sign Out" }).click();
  delayed.resolve();
  await expect(page.getByLabel("Password")).toBeVisible();
  await expect(page.getByText(task.title)).toHaveCount(0);
});

const scope = { origin, owner, project: project.id, task: task.id };

async function openEditor(page: Page) {
  await page.goto("/");
  await page.getByRole("button", { name: /Lisbon/ }).click();
  await page.getByRole("button", { name: /Edit Status for Book the train/ }).click();
  const dialog = page.getByRole("dialog", { name: "Task Details" });
  const status = dialog.getByRole("combobox", { name: "Status" });
  const save = dialog.getByRole("button", { name: "Save Changes" });
  const refresh = dialog.getByRole("button", { name: "Refresh" });
  await expect(save).toBeDisabled();
  await status.selectOption("done");
  return { dialog, status, save, refresh };
}

test("Android reviews a conflict and only saves the draft on explicit confirmation", async ({
  page,
}) => {
  let current = task;
  const writes: object[] = [];
  const delayed = Promise.withResolvers<void>();
  await bridge(page, async (name, args) => {
    switch (name) {
      case "plugin:reader|restore":
        return account;
      case "plugin:reader|projects":
        return { items: [project], total: 1 };
      case "plugin:reader|tasks":
        return { items: [current], total: 1 };
      case "plugin:reader|status":
        writes.push(args);
        if (writes.length === 1) return { code: "CONFLICT", message: "private details" };
        await delayed.promise;
        current = { ...current, status: "done", revision: "9007199254740995" };
        return current;
      case "plugin:reader|task":
        expect(args).toEqual(scope);
        current = {
          ...current,
          title: "Book tickets",
          status: "todo",
          revision: "9007199254740994",
        };
        return current;
      default:
        throw new Error(name);
    }
  });
  const { dialog, status, save, refresh } = await openEditor(page);
  await page.context().setOffline(true);
  await expect(dialog.getByRole("status")).toContainText("Offline");
  await expect(save).toBeDisabled();
  await page.context().setOffline(false);
  await expect(save).toBeEnabled();
  expect(writes).toEqual([]);
  await save.click();
  await expect(dialog.getByRole("alert")).toContainText("The task changed");
  await expect(dialog).not.toContainText("private details");
  await expect(status).toBeDisabled();
  await refresh.click();
  await expect(dialog.getByRole("status")).toContainText("Todo");
  await expect(dialog.getByRole("heading", { name: "Book tickets" })).toBeVisible();
  await expect(status).toHaveValue("done");
  expect(writes).toEqual([{ ...scope, status: "done", revision: task.revision }]);
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
  await save.click();
  await expect(dialog.getByRole("button", { name: "Saving…" })).toBeDisabled();
  await page.keyboard.press("Escape");
  await expect(dialog).toBeVisible();
  delayed.resolve();
  await expect(dialog).toHaveCount(0);
  await expect(
    page.getByRole("button", { name: /Edit Status for Book tickets, Done/ })
  ).toBeVisible();
  expect(writes).toEqual([
    { ...scope, status: "done", revision: task.revision },
    { ...scope, status: "done", revision: "9007199254740994" },
  ]);
});

test("Android requires review for an invalid save response and drops a denied session", async ({
  page,
}) => {
  let signedIn = true;
  let writes = 0;
  let reads = 0;
  await bridge(page, (name) => {
    switch (name) {
      case "plugin:reader|restore":
        return signedIn ? account : { origin };
      case "plugin:reader|projects":
        return { items: [project], total: 1 };
      case "plugin:reader|tasks":
        return { items: [task], total: 1 };
      case "plugin:reader|status":
        writes++;
        return { ...task, id: project.id, status: "done", revision: "9007199254740994" };
      case "plugin:reader|task":
        if (++reads === 1) return { ...task, revision: 1 };
        signedIn = false;
        return { code: "DENIED" };
      default:
        throw new Error(name);
    }
  });
  const { dialog, refresh } = await openEditor(page);
  await dialog.getByRole("button", { name: "Save Changes" }).click();
  await expect(dialog.getByRole("alert")).toContainText("Couldn’t confirm the save");
  await refresh.click();
  await expect(dialog.getByRole("alert")).toContainText("Couldn’t refresh");
  await refresh.click();
  await expect(page.getByLabel("Password")).toBeVisible();
  await expect(page.getByText(task.title)).toHaveCount(0);
  expect(writes).toBe(1);
});

test("Android hides edits during foreground checks and keeps an uncertain save for review", async ({
  page,
}) => {
  let verification: Promise<unknown> = Promise.resolve(account);
  const pending = Promise.withResolvers<{ code: string }>();
  let writes = 0;
  let reviews = 0;
  await bridge(page, (name, args) => {
    switch (name) {
      case "plugin:reader|restore":
        return verification;
      case "plugin:reader|projects":
        return { items: [project], total: 1 };
      case "plugin:reader|tasks":
        return { items: [task], total: 1 };
      case "plugin:reader|status":
        writes++;
        return pending.promise;
      case "plugin:reader|task":
        expect(args).toEqual(scope);
        reviews++;
        return task;
      default:
        throw new Error(name);
    }
  });
  const { dialog, status, save, refresh } = await openEditor(page);
  async function foreground() {
    const check = Promise.withResolvers<unknown>();
    verification = check.promise;
    await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
    await expect(page.getByRole("status")).toContainText("Checking your session");
    await expect(page.locator("dialog")).toHaveCount(0);
    await expect(page.getByText(account.displayName)).toHaveCount(0);
    await expect(page.getByText(task.title)).toHaveCount(0);
    return check;
  }

  const first = await foreground();
  first.resolve(account);
  await expect(status).toHaveValue("done");
  await save.click();
  await expect.poll(() => writes).toBe(1);
  const second = await foreground();
  pending.resolve({ code: "UNAVAILABLE" });
  second.resolve(account);
  await expect(dialog.getByRole("alert")).toContainText("Couldn’t confirm the save");
  await expect(status).toHaveValue("done");
  await expect(save).toHaveCount(0);
  await refresh.click();
  await expect(save).toBeEnabled();
  expect(reviews).toBe(1);
  expect(writes).toBe(1);

  const last = await foreground();
  last.resolve({ code: "DENIED" });
  await expect(page.getByRole("alert")).toContainText("Your session ended");
  await expect(page.locator("dialog")).toHaveCount(0);
  await expect(page.getByText(task.title)).toHaveCount(0);
  await expect(page.getByText(account.displayName)).toHaveCount(0);
});

for (const change of [{ owner: project.id }, { origin: "https://second.example.com" }]) {
  test(`Android forgets edits when the verified ${Object.keys(change)[0]} changes`, async ({
    page,
  }) => {
    let current = account;
    await bridge(page, (name) => {
      switch (name) {
        case "plugin:reader|restore":
          return current;
        case "plugin:reader|projects":
          return { items: [project], total: 1 };
        case "plugin:reader|tasks":
          return { items: [task], total: 1 };
        default:
          throw new Error(name);
      }
    });
    await openEditor(page);
    current = { ...account, ...change, displayName: "New Account" };
    await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
    await expect(page.getByText(current.displayName)).toBeVisible();
    await expect(page.locator("dialog")).toHaveCount(0);
    await expect(page.getByText(task.title)).toHaveCount(0);
  });
}
