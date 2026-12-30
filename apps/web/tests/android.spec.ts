import AxeBuilder from "@axe-core/playwright";
import type { ProjectDto, TaskDto, ViewLayoutDto } from "@milestones/contracts";
import { expect, type Locator, type Page, test } from "@playwright/test";
import { client, ready, server } from "@serenity-kit/opaque";

const origin = "https://planner.example.com";
const username = "planner";
const password = "test planner password";
const owner = "01994860-38b2-7123-8316-78234be12230";
const defaultVault = { state: "unlocked", access: "server", stay: false, renewing: false };
const privateVault = { ...defaultVault, access: "end_to_end", stay: true };
const kid = "AbCdEfGhIjKlMnOpQrStUv";

function lockedVault(ways: string[]) {
  return { state: "locked", ways, rollback: false, keyLost: false, kid, epoch: 1 };
}

const account = {
  origin,
  owner,
  username: "casey",
  displayName: "Casey Chen",
  administrator: false,
  expires: undefined,
  encryption: defaultVault as object,
};
type Fields = "id" | "title" | "status" | "end";
const project: Pick<ProjectDto, Fields | "start" | "goalId" | "archived"> = {
  id: "01994860-38b2-7123-8316-78234be12231",
  title: "Lisbon",
  status: "inProgress",
  start: null,
  end: null,
  goalId: null,
  archived: false,
};
const task: Pick<TaskDto, Fields | "revision"> = {
  id: "01994860-38b2-7123-8316-78234be12232",
  title: "Book the train",
  revision: "9007199254740993",
  status: "inProgress",
  end: "2030-10-10",
};

// Every page also reads these. A test that says nothing about them has none.
const blank: Record<string, object> = {
  "plugin:reader|goals": { items: [], total: 0 },
  "plugin:reader|sync": {},
  "plugin:reader|problems": { items: [] },
  "plugin:reader|planning_progress": { items: [], total: 0 },
  "plugin:reader|open_tasks": { items: [], total: 0 },
  "plugin:reader|views": { items: [], hidden: 0 },
  "plugin:reader|ai_provider": { data: null },
};

// A simulated Android bridge exercises the production UI and OPAQUE worker, not a device.
async function bridge(page: Page, invoke: (name: string, args: Record<string, string>) => unknown) {
  // Give each simulated device its own session lifetime, even in a long-lived worker.
  const expires = Date.now() + 600_000;
  await page.setViewportSize({ width: 360, height: 740 });
  await page.exposeFunction("reader", async (name: string, args: Record<string, string>) => {
    try {
      const reply = await invoke(name, args);
      if (reply && typeof reply === "object" && "expires" in reply && reply.expires === undefined)
        return { ...reply, expires };
      return reply;
    } catch (error) {
      if (error instanceof Error && error.message === name && name in blank) return blank[name];
      throw error;
    }
  });
  await page.addInitScript(() => {
    class Channel {
      onmessage?: (value: unknown) => void;
    }
    let events: Channel | undefined;
    let generation: string | undefined;
    let watches = 0;
    let bindings = 0;
    window.addEventListener("changes", (event) => {
      events?.onmessage?.({ generation, ...(event as CustomEvent).detail });
    });
    Object.assign(window, { stream: () => ({ generation, bindings, watches }) });
    const core = {
      Channel,
      async invoke(name: string, args: object) {
        switch (name) {
          case "app_info":
            return { platform: "android" };
          case "plugin:reader|bind": {
            events = (args as { events: Channel }).events;
            bindings++;
            if ("rejectBind" in window) throw new Error("Binding failed");
            return;
          }
          case "plugin:reader|watch": {
            generation = (args as { generation: string }).generation;
            watches++;
            return;
          }
          case "plugin:reader|stop": {
            if (generation === (args as { generation: string }).generation) generation = undefined;
            return;
          }
        }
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

async function openAssistant(page: Page) {
  await page.getByRole("button", { name: "Search", exact: true }).click();
  await page
    .getByRole("dialog", { name: "Search" })
    .getByRole("button", { name: "Ask AI" })
    .click();
}

function accountMenu(page: Page, name = account.displayName) {
  return page.getByRole("button", { name: `${name} menu`, exact: true });
}

test("Android closes server access with a confirmed recovery key and passphrase", async ({
  page,
}) => {
  const key = "fixture recovery key";
  const passphrase = "a separate fixture passphrase";
  const access: Record<string, string>[] = [];
  await bridge(page, (name, args) => {
    switch (name) {
      case "plugin:reader|restore":
        return account;
      case "plugin:reader|projects":
        return { items: [], total: 0 };
      case "plugin:reader|recovery_key":
        expect(args).toEqual({ origin, owner });
        return { key };
      case "plugin:reader|vault_access":
        access.push(args);
        return { ...account, encryption: { ...defaultVault, access: "end_to_end" } };
      default:
        throw new Error(name);
    }
  });
  await page.goto("/");
  await accountMenu(page).click();
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  const settings = page.getByRole("dialog", { name: "Settings" });
  await expect(settings.getByLabel("Passphrase", { exact: true })).toHaveCount(0);
  await settings.getByRole("button", { name: "Enable end-to-end encryption", exact: true }).click();
  await expect(settings.getByText(key)).toBeVisible();
  const confirm = settings.getByRole("button", {
    name: "Enable end-to-end encryption",
    exact: true,
  });
  await expect(confirm).toBeDisabled();
  await settings.getByLabel("I saved my recovery key").check();
  await settings.getByLabel("Passphrase", { exact: true }).fill(passphrase);
  await settings.getByLabel("Confirm Passphrase", { exact: true }).fill("a different passphrase");
  await confirm.click();
  await expect(settings.getByText("The passphrases don’t match.")).toBeVisible();
  expect(access).toEqual([]);
  await settings.getByLabel("Confirm Passphrase", { exact: true }).fill(passphrase);
  await confirm.click();
  await expect(settings.getByText("End-to-end encryption is enabled.")).toBeVisible();
  expect(access).toEqual([{ origin, owner, access: "end_to_end", key, passphrase }]);
  await expect(settings.getByLabel("Passphrase", { exact: true })).toHaveCount(0);
  await expect(settings.getByText(key)).toHaveCount(0);
});

for (const passwordRecovery of [false, true]) {
  test(`Android lockout guidance follows advertised email recovery (${passwordRecovery})`, async ({
    page,
  }) => {
    let handoff = false;
    await bridge(page, (name, args) => {
      switch (name) {
        case "plugin:reader|restore":
          return { origin, password: true, passwordRecovery };
        case "plugin:reader|password_recovery":
          expect(args).toEqual({ origin });
          handoff = true;
          return {};
        case "plugin:reader|start":
          return { code: "ACCOUNT_LOCKED" };
        default:
          throw new Error(name);
      }
    });
    await page.goto("/");
    const forgot = page.getByRole("button", { name: "Forgot password?" });
    if (passwordRecovery) {
      await forgot.click();
      await expect.poll(() => handoff).toBe(true);
    } else {
      await expect(forgot).toHaveCount(0);
    }
    await page.getByLabel("Username").fill("casey");
    await page.getByLabel("Password").fill("fixture password");
    await page.getByRole("button", { name: "Sign In", exact: true }).click();
    const alert = page.getByRole("alert");
    await expect(alert).toContainText("ask your administrator");
    if (passwordRecovery) await expect(alert).toContainText("password recovery by email");
    else await expect(alert).not.toContainText("password recovery by email");
  });
}

test("lists Android sessions and ends only the selected other devices", async ({ page }) => {
  const date = "2026-03-25T00:00:00Z";
  const current = {
    id: "01994860-38b2-7123-8316-78234be12290",
    current: true,
    createdAt: date,
    lastUsedAt: date,
    userAgent: "Android app",
  };
  const laptop = {
    ...current,
    id: "01994860-38b2-7123-8316-78234be12291",
    current: false,
    userAgent: "Laptop browser",
  };
  const tablet = {
    ...laptop,
    id: "01994860-38b2-7123-8316-78234be12292",
    userAgent: "Tablet browser",
  };
  let sessions = [current, laptop, tablet];
  const ended: Record<string, string>[] = [];
  await bridge(page, (name, args) => {
    switch (name) {
      case "plugin:reader|restore":
        return account;
      case "plugin:reader|projects":
        return { items: [], total: 0 };
      case "plugin:reader|sessions":
        expect(args).toEqual({ origin, owner });
        return { items: sessions, total: sessions.length };
      case "plugin:reader|end_sessions":
        ended.push(args);
        sessions = args.id ? sessions.filter(({ id }) => id !== args.id) : [current];
        return {};
      default:
        throw new Error(name);
    }
  });

  await page.goto("/");
  await accountMenu(page).click();
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("button", { name: "Active Sessions", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Active Sessions" });
  const thisDevice = dialog.getByRole("listitem").filter({ hasText: "Android app" });
  await expect(thisDevice.getByText("This Device")).toBeVisible();
  await expect(thisDevice.getByRole("button", { name: "End Session" })).toHaveCount(0);
  const laptopRow = dialog.getByRole("listitem").filter({ hasText: "Laptop browser" });
  await laptopRow.getByRole("button", { name: "End Session" }).click();
  await dialog.getByRole("button", { name: "Confirm End Session", exact: true }).click();
  await expect(laptopRow).toHaveCount(0);
  await expect(dialog.getByText("Tablet browser")).toBeVisible();
  await dialog.getByRole("button", { name: "End Other Sessions", exact: true }).click();
  await dialog.getByRole("button", { name: "Confirm End Other Sessions", exact: true }).click();
  await expect(dialog.getByRole("listitem")).toHaveCount(1);
  await expect(thisDevice).toBeVisible();
  await expect(dialog.getByText("Other sessions ended.")).toBeVisible();
  expect(ended).toEqual([
    { origin, owner, id: laptop.id },
    { origin, owner },
  ]);
  await dialog.getByRole("button", { name: "Back to Settings" }).click();
  await expect(page.getByRole("dialog", { name: "Settings" })).toBeVisible();
});

for (const administrator of [true, false]) {
  test(`Android account management uses the selected server browser (${administrator})`, async ({
    page,
  }) => {
    const requests: Record<string, string>[] = [];
    await bridge(page, (name, args) => {
      switch (name) {
        case "plugin:reader|restore":
          return { ...account, administrator };
        case "plugin:reader|projects":
          return { items: [], total: 0 };
        case "plugin:reader|open_account_management":
          requests.push(args);
          return requests.length === 1 ? { code: "FORBIDDEN" } : {};
        default:
          throw new Error(name);
      }
    });

    await page.goto("/");
    await accountMenu(page).click();
    await page.getByRole("button", { name: "Settings", exact: true }).click();
    const dialog = page.getByRole("dialog", { name: "Settings" });
    const open = dialog.getByRole("button", { name: "Manage Accounts in Browser" });
    if (!administrator) {
      await expect(open).toHaveCount(0);
      expect(requests).toEqual([]);
      return;
    }
    await expect(
      dialog.getByText("Sign in on the web and open Settings → Manage Accounts.")
    ).toBeVisible();
    await open.click();
    await expect(dialog.getByRole("alert")).toHaveText(
      "You don’t have permission to manage accounts."
    );
    await open.click();
    await expect(dialog.getByRole("alert")).toHaveCount(0);
    await expect(open).toBeEnabled();
    expect(requests).toEqual([
      { origin, owner },
      { origin, owner },
    ]);
    await page.context().setOffline(true);
    await expect(open).toHaveCount(0);
    expect(requests).toHaveLength(2);
  });
}

test("changes a phone password through the guarded native bridge", async ({ page }) => {
  test.setTimeout(60000);
  await ready;
  const current = "a local fixture current password";
  const replacement = "a local fixture replacement password";
  const serverSetup = server.createSetup();
  const registration = (userIdentifier: string, registrationRequest: string) =>
    server.createRegistrationResponse({ serverSetup, userIdentifier, registrationRequest });
  const initial = client.startRegistration({ password: current });
  const stored = client.finishRegistration({
    password: current,
    clientRegistrationState: initial.clientRegistrationState,
    ...registration("initial", initial.registrationRequest),
  }).registrationRecord;
  let stepUp = true;
  let pending: string;
  let changed = 0;
  let slotUpdates = 0;
  await bridge(page, (name, args) => {
    switch (name) {
      case "plugin:reader|restore":
        return account;
      case "plugin:reader|projects":
        return { items: [], total: 0 };
      case "plugin:reader|password_policy":
        expect(args).toEqual({ origin, owner });
        return { passwordMinLength: 15 };
      case "plugin:reader|password_start": {
        expect(args).toEqual({
          origin,
          owner,
          credentialRequest: expect.any(String),
          registrationRequest: expect.any(String),
        });
        if (stepUp) {
          stepUp = false;
          return { code: "STEP_UP_REQUIRED" };
        }
        const login = server.startLogin({
          serverSetup,
          registrationRecord: stored,
          startLoginRequest: args.credentialRequest,
          userIdentifier: "initial",
        });
        pending = login.serverLoginState;
        return {
          ...registration("replacement", args.registrationRequest),
          credentialResponse: login.loginResponse,
          change: owner,
          expiresAt: "2030-01-01T00:00:00Z",
        };
      }
      case "plugin:reader|password_finish":
        expect(args).toEqual({
          origin,
          owner,
          change: owner,
          credentialFinalization: expect.any(String),
          serverProof: expect.any(String),
          registrationRecord: expect.any(String),
        });
        expect(
          server.finishLogin({
            serverLoginState: pending,
            finishLoginRequest: args.credentialFinalization,
          }).sessionKey
        ).toBeTruthy();
        expect(args.registrationRecord).not.toBe(stored);
        changed += 1;
        return {};
      case "plugin:reader|password_slot":
        expect(args).toEqual({ origin, owner, exportKey: expect.any(String) });
        expect(args.exportKey).not.toBe(replacement);
        expect(changed).toBe(1);
        slotUpdates += 1;
        return {};
      default:
        throw new Error(name);
    }
  });

  await page.goto("/");
  await accountMenu(page).click();
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("button", { name: "Change Password", exact: true }).click();
  const form = page.getByRole("dialog", { name: "Change Password" });
  async function submit() {
    await form.getByLabel("Current Password").fill(current);
    await form.getByLabel("New Password", { exact: true }).fill(replacement);
    await form.getByLabel("Confirm New Password").fill(replacement);
    await form.getByRole("button", { name: "Change Password", exact: true }).click();
  }
  await submit();
  await expect.poll(() => stepUp, { timeout: 15000 }).toBe(false);
  await expect(form.getByRole("alert")).toContainText("with your second factor");
  expect(changed).toBe(0);
  await submit();
  await expect.poll(() => slotUpdates, { timeout: 15000 }).toBe(1);
  await expect(form.getByRole("status")).toContainText("Password changed.");
  expect(changed).toBe(1);
  expect(slotUpdates).toBe(1);
});

const savedTable = {
  id: "01994860-38b2-7123-8316-78234be12236",
  projectId: project.id,
  title: "High Priority",
  revision: "9007199254740994",
  filter: "priority:high",
  sort: [
    { field: "priority", direction: "desc" },
    { field: "due", direction: "desc" },
  ],
};
const tableTask = {
  ...task,
  projectId: project.id,
  parentTaskId: null,
  start: "2030-09-10",
  priority: "high",
  estimate: 0,
  trackedMinutes: 45,
};

function savedView({ id, projectId, title }: typeof board, layout: ViewLayoutDto) {
  return { items: [{ id, projectId, title, layout }], hidden: 0 };
}

async function openTable(
  page: Page,
  read: (offset: number) => unknown,
  extra?: (name: string, args: Record<string, string>) => unknown,
  restore = () => account
) {
  const scope = { origin, owner, project: project.id };
  await bridge(page, (name, args) => {
    switch (name) {
      case "plugin:reader|restore":
        return restore();
      case "plugin:reader|projects":
        return { items: [project], total: 1 };
      case "plugin:reader|tasks":
        return { items: [task], total: 1 };
      case "plugin:reader|ai_provider":
        return { data: null };
      case "plugin:reader|views":
        expect(args).toEqual(scope);
        return savedView(savedTable, "table");
      case "plugin:reader|table":
        expect(args).toEqual({ ...scope, view: savedTable.id, offset: expect.any(Number) });
        return read(Number(args.offset));
      default:
        if (extra && !(name in blank)) return extra(name, args);
        throw new Error(name);
    }
  });
  await page.goto("/");
  await page.getByRole("link", { name: /Lisbon/ }).click();
  await page.getByRole("link", { name: savedTable.title, exact: true }).click();
}

test.describe("Android saved Tables on a phone", () => {
  test.use({ hasTouch: true, isMobile: true });
  test("charts the full saved Table filter and rejects stale aggregate data", async ({ page }) => {
    const items = Array.from({ length: 20 }, (_, index) => ({
      ...tableTask,
      id: task.id.slice(0, -3) + index.toString(16).padStart(3, "0"),
    }));
    const stats = { taskCount: 21, valueCount: 20, sum: 40, average: 2, min: 2, max: 2 };
    const calls: string[] = [];
    await openTable(
      page,
      () => ({ view: savedTable, items, total: 21 }),
      (name, args) => {
        expect(name).toBe("plugin:reader|table_aggregates");
        const { groupBy } = args;
        expect(args).toEqual({
          origin,
          owner,
          project: project.id,
          view: savedTable.id,
          revision: savedTable.revision,
          groupBy,
        });
        calls.push(groupBy);
        const status = groupBy === "status";
        return {
          revision: status ? savedTable.revision : task.revision,
          data: {
            overall: stats,
            groups: [
              status
                ? { kind: "status", status: "inProgress", stats }
                : { kind: "priority", priority: "high", stats },
            ],
          },
        };
      }
    );

    const group = page.getByLabel("Chart By");
    await expect(group).toHaveValue("");
    expect(calls).toEqual([]);
    await group.selectOption("status");
    const counts = page.getByRole("list", { name: "Task count by status" });
    await expect(counts.getByRole("listitem")).toHaveText("In Progress21");
    await expect(page.getByRole("table", { name: "Estimate summary" })).toBeVisible();
    await page.getByLabel("Chart Value").selectOption("sum");
    await expect(
      page.getByRole("list", { name: "Estimate sum by status" }).getByRole("listitem")
    ).toHaveText("In Progress40");
    expect(calls).toEqual(["status"]);
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(
      true
    );

    await group.selectOption("priority");
    await expect(page.getByRole("alert")).toContainText("Couldn’t load the chart.");
    await expect(page.getByRole("table", { name: "Estimate summary" })).toHaveCount(0);
    expect(calls).toEqual(["status", "priority"]);
  });
  test("reads iteration progress from the saved Table with the exact revision", async ({
    page,
  }) => {
    let calls = 0;
    await openTable(
      page,
      () => ({ view: savedTable, items: [tableTask], total: 1 }),
      (name, args) => {
        expect(name).toBe("plugin:reader|table_iteration_progress");
        expect(args).toEqual({
          origin,
          owner,
          project: project.id,
          view: savedTable.id,
          revision: savedTable.revision,
          offset: 0,
        });
        calls++;
        return {
          revision: savedTable.revision,
          total: 1,
          items: [
            {
              fieldId: "01994860-38b2-7123-8316-78234be12244",
              fieldTitle: "Sprints",
              iteration: {
                id: "01994860-38b2-7123-8316-78234be12245",
                ordinal: 1,
                durationDays: 2,
                firstDate: "2026-03-01",
                lastDate: "2026-03-02",
                name: "Discovery",
              },
              planned: 3,
              done: 1,
            },
          ],
        };
      }
    );
    expect(calls).toBe(0);
    await page.getByText("Iteration Progress", { exact: true }).click();
    const result = page.getByRole("table", { name: "Iteration progress", exact: true });
    await expect(result.getByRole("rowheader")).toHaveText("Sprints · Discovery");
    await expect(result.getByRole("cell")).toHaveText(["2026-03-01 – 2026-03-02", "3", "1"]);
    expect(calls).toBe(1);
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(
      true
    );
  });

  test("reads whole-project progress only after opening its history", async ({ page }) => {
    let reads = 0;
    await openTable(
      page,
      () => ({ view: savedTable, items: [tableTask], total: 1 }),
      (name, args) => {
        expect(name).toBe("plugin:reader|project_progress");
        expect(args).toEqual({ origin, owner, project: project.id });
        reads++;
        return {
          data: [
            { day: "2026-03-01", progress: { total: 6, done: 1 } },
            { day: "2026-04-04", progress: { total: 9, done: 4 } },
          ],
        };
      }
    );
    const history = page.getByText("Project Progress History", { exact: true });
    await expect(history).toBeVisible();
    expect(reads).toBe(0);
    await history.click();
    const table = page.getByRole("table", { name: "Recorded project progress" });
    await expect(table.getByRole("rowheader")).toHaveText(["2026-03-01", "2026-04-04"]);
    await page.getByLabel("History Range").selectOption("month");
    await expect(table.getByRole("rowheader")).toHaveText(["2026-04-04"]);
    await expect(table.getByRole("cell")).toHaveText(["9", "4"]);
    expect(reads).toBe(1);
  });
  test("browses server-ordered pages past 100 and refreshes the filtered rows after editing", async ({
    page,
  }) => {
    test.setTimeout(60000);
    const rows = Array.from({ length: 106 }, (_, position) => {
      const number = 106 - position;
      return {
        ...tableTask,
        id: task.id.slice(0, -3) + number.toString(16).padStart(3, "0"),
        title: `Task ${number}`,
        start: null,
        end: `2030-0${1 + Math.floor(number / 28)}-${String(1 + (number % 28)).padStart(2, "0")}`,
      };
    });
    const target = rows[100];
    const offsets: number[] = [];
    let remaining = rows;
    let updated = false;
    let serveStale = false;
    await openTable(
      page,
      (offset) => {
        offsets.push(offset);
        const matching =
          updated && !serveStale ? remaining.filter((row) => row.id !== target.id) : remaining;
        return {
          view: savedTable,
          items: matching.slice(offset, offset + 20),
          total: matching.length,
        };
      },
      (name, args) => {
        const details = {
          id: target.id,
          title: target.title,
          description: "Check the timetable",
          status: target.status,
          priority: target.priority,
          revision: target.revision,
        };
        const scope = { origin, owner, project: project.id, task: target.id };
        if (name === "plugin:reader|task") {
          expect(args).toEqual(scope);
          return details;
        }
        expect(name).toBe("plugin:reader|patch");
        expect(args).toEqual({ ...scope, revision: target.revision, patch: { priority: "low" } });
        updated = true;
        serveStale = true;
        return { ...details, priority: "low", revision: savedTable.revision };
      }
    );

    await expect(page.getByText(savedTable.filter, { exact: true })).toBeVisible();
    await expect(page.getByText("Priority (Descending), Due Date (Descending)")).toBeVisible();
    await expect(page.getByRole("article").first()).toContainText("Task 106");
    const pager = page.getByRole("navigation", { name: "Pages" });
    await expect(pager).toContainText("Page 1 of 6");
    for (let index = 2; index <= 6; index++) {
      await pager.getByRole("button", { name: "Next" }).tap();
      await expect(pager).toContainText(`Page ${index} of 6`);
    }
    await expect(pager.getByRole("button", { name: "Next" })).toBeDisabled();
    await expect(page.getByRole("article")).toHaveCount(6);
    await expect(page.getByRole("heading", { name: savedTable.title })).toBeFocused();
    const edit = page.getByRole("button", {
      name: `Edit Task Details for ${target.title}`,
      exact: true,
    });
    const card = page.getByRole("article").filter({ has: edit });
    await expect(card).toContainText("In Progress");
    await expect(card).toContainText("High · 0 pts · 45 min");
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(
      true
    );
    expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
    remaining = rows.slice(0, 101);
    await page.getByRole("button", { name: "Refresh" }).tap();
    await expect(page.getByRole("article")).toHaveCount(1);
    await edit.tap();
    const dialog = page.getByRole("dialog", { name: "Task Details" });
    await dialog.getByLabel("Priority").selectOption("low");
    await dialog.getByRole("button", { name: "Save Changes" }).tap();
    await expect(dialog).toHaveCount(0);
    await expect(page.getByRole("alert")).toContainText("Couldn’t load this page");
    await expect(edit).toHaveCount(0);
    serveStale = false;
    await page.getByRole("button", { name: "Refresh" }).tap();
    await expect(pager).toContainText("Page 5 of 5");
    await expect(page.getByRole("article")).toHaveCount(20);
    await expect(edit).toHaveCount(0);
    await pager.getByRole("button", { name: "Previous" }).tap();
    await expect(pager).toContainText("Page 4 of 5");
    expect(offsets).toEqual([0, 20, 40, 60, 80, 100, 100, 100, 100, 80, 60]);
  });
});

test("Android hides malformed and stale Table pages until a valid response arrives", async ({
  page,
}) => {
  const good = { view: savedTable, items: [tableTask], total: 1 };
  const responses = [
    { ...good, view: { ...savedTable, projectId: task.id } },
    { ...good, view: { ...savedTable, id: task.id } },
    { ...good, items: [{ ...tableTask, projectId: task.id }] },
    { ...good, items: [{ ...tableTask, parentTaskId: task.id }] },
    { ...good, items: [{ ...tableTask, revision: "9223372036854775808" }] },
    { ...good, view: { ...savedTable, sort: [{ field: "due", direction: "unknown" }] } },
    { ...good, items: [tableTask, tableTask], total: 2 },
    { ...good, total: 125 },
    { code: "CONFLICT" },
  ];
  const attempts = responses.length;
  await openTable(page, () => responses.shift() ?? good);
  const refresh = page.getByRole("button", { name: "Refresh" });
  for (let remaining = attempts - 1; remaining >= 0; remaining--) {
    await expect.poll(() => responses.length).toBe(remaining);
    await expect(page.getByRole("alert")).toContainText("Couldn’t load this page");
    await expect(page.getByRole("article")).toHaveCount(0);
    await refresh.click();
  }
  await expect(page.getByRole("heading", { name: task.title })).toBeVisible();
  await page.getByRole("link", { name: "Tasks", exact: true }).click();
  await expect(page.getByRole("heading", { name: task.title })).toBeVisible();
  await expect(page.getByText(savedTable.filter, { exact: true })).toHaveCount(0);
});

test("Android keeps a warm Table read-only offline and rechecks live and foreground account changes", async ({
  page,
  context,
}) => {
  let title = tableTask.title;
  let current = account;
  let reads = 0;
  let checks = 0;
  let wait: ((value: object) => void) | undefined;
  let defer = false;
  await openTable(
    page,
    () => {
      reads++;
      if (defer)
        return new Promise((resolve) => {
          wait = resolve;
        });
      return { view: savedTable, items: [{ ...tableTask, title }], total: 1 };
    },
    (name) => {
      throw new Error(name);
    },
    () => {
      checks++;
      return current;
    }
  );
  // The Tasks page shows the same title, so wait for the Table itself.
  await expect(page.getByText(savedTable.filter, { exact: true })).toBeVisible();
  await expect(page.getByRole("heading", { name: title })).toBeVisible();
  await context.setOffline(true);
  await expect(page.getByText("Offline. Changes are unavailable.")).toBeVisible();
  await expect(page.getByRole("heading", { name: title })).toBeVisible();
  await expect(page.getByRole("button", { name: `Edit Task Details for ${title}` })).toBeDisabled();
  expect(reads).toBe(1);
  title = "Changed While Offline";
  await context.setOffline(false);
  await expect(page.getByRole("heading", { name: title })).toBeVisible();
  expect(checks).toBe(2);
  await expect.poll(async () => (await stream(page)).generation).toBeTruthy();
  title = "Changed Live";
  await signal(page, { cursor: "10" });
  await expect(page.getByRole("heading", { name: title })).toBeVisible();
  title = "Changed While Away";
  await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
  await expect(page.getByRole("heading", { name: title })).toBeVisible();
  expect(checks).toBe(3);

  defer = true;
  await page.getByRole("button", { name: "Refresh" }).click();
  await expect.poll(() => typeof wait).toBe("function");
  current = { ...account, owner: task.id, displayName: "Different Account" };
  await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
  await expect(accountMenu(page, current.displayName)).toBeVisible();
  wait?.({ view: savedTable, items: [{ ...tableTask, title }], total: 1 });
  await expect(page.getByRole("heading", { name: "Home", exact: true })).toBeAttached();
  await expect(page.getByText(title, { exact: true })).toHaveCount(0);
  await expect(page.getByText(savedTable.title, { exact: true })).toHaveCount(0);
});

test("Android signs into an OIDC-only server through the native sign-in command", async ({
  page,
}) => {
  let attempts = 0;
  await bridge(page, (name, args) => {
    switch (name) {
      case "plugin:reader|restore":
        return {};
      case "plugin:reader|connect":
        expect(args).toEqual({ origin });
        return { origin, password: false, oidc: "Authelia" };
      case "plugin:reader|oidc_sign_in":
        expect(args).toEqual({ origin });
        return ++attempts === 1 ? { code: "CANCELLED" } : account;
      case "plugin:reader|projects":
      case "plugin:reader|goals":
        return { items: [], total: 0 };
      case "plugin:reader|ai_provider":
        return { data: null };
      default:
        throw new Error(name);
    }
  });
  await page.goto("/");
  await page.getByLabel("Server URL").fill(origin);
  await page.getByRole("button", { name: "Connect to Server" }).click();
  await expect(page.getByLabel("Password")).toHaveCount(0);
  const signIn = page.getByRole("button", { name: "Sign In With Authelia" });
  await signIn.click();
  await expect(page.getByRole("alert")).toHaveText("Sign-in cancelled.");
  await signIn.click();
  await expect(accountMenu(page)).toBeVisible();
});

test("Android picks a remembered provider account or names a separate one", async ({ page }) => {
  const office = { id: "oidc", name: "First account" };
  const study = { id: "01994860-38b2-7123-8316-78234be12231", name: "Study" };
  const provider = { origin, password: false, oidc: "Authelia", providerAccounts: [office, study] };
  const choices: object[] = [];
  await bridge(page, (name, args) => {
    switch (name) {
      case "plugin:reader|restore":
        return provider;
      case "plugin:reader|oidc_sign_in":
        choices.push(args);
        return choices.length === 1 ? { code: "PROVIDER_ACCOUNT" } : account;
      case "plugin:reader|projects":
      case "plugin:reader|goals":
        return { items: [], total: 0 };
      case "plugin:reader|ai_provider":
        return { data: null };
      default:
        throw new Error(name);
    }
  });
  await page.goto("/");
  const pick = page.getByLabel("Account on this device");
  const signIn = page.getByRole("button", { name: "Sign In With Authelia" });
  await pick.selectOption(study.id);
  await signIn.click();
  await expect(page.getByRole("alert")).toHaveText(
    "Choose the matching account on the provider’s sign-in page."
  );
  await pick.selectOption("new");
  await expect(signIn).toBeDisabled();
  await page.getByLabel("Name for this account on this device").fill("Personal");
  await signIn.click();
  await expect(accountMenu(page)).toBeVisible();
  expect(choices).toEqual([
    { origin, account: study.id },
    { origin, name: "Personal" },
  ]);
});

test("Android signs in with the password worker and reads projects and tasks only over IPC", async ({
  page,
}) => {
  test.setTimeout(120000);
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
  let finished = 0;
  let guest: { origin?: string } = {};
  let mfa = true;
  let known: string | undefined;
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
        expect(args).toEqual({
          origin,
          username,
          credentialRequest: expect.any(String),
          device: known,
        });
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
        expect(args).toEqual({
          origin,
          login: "step",
          credentialFinalization: expect.any(String),
          serverProof: expect.any(String),
        });
        expect(
          server.finishLogin({ serverLoginState, finishLoginRequest: args.credentialFinalization })
            .sessionKey
        ).toBeTruthy();
        finished++;
        if (mfa) return { code: "MFA", message: "private details" };
        signedIn = true;
        return { ...account, device: "known-device" };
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
    const next = finished + 1;
    await page.getByLabel("Username").fill(username);
    await page.getByLabel("Password").fill(password);
    await page.getByRole("button", { name: "Sign In" }).click();
    await expect.poll(() => finished, { timeout: 15000 }).toBe(next);
  };
  await login();
  await expect(page.getByRole("alert")).toContainText("second step");
  await expect(page.getByText("private details")).toHaveCount(0);
  mfa = false;
  await login();
  const card = page.getByRole("link", { name: /Lisbon/ });
  await expect(card).toBeVisible();
  await page.reload();
  await card.click();
  await expect(page.getByRole("heading", { name: task.title })).toBeVisible();
  await expect(page.getByRole("region", { name: "In Progress" })).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
  await page.context().setOffline(true);
  await expect(page.getByText("Offline. Changes are unavailable.")).toBeVisible();
  await accountMenu(page).click();
  await page.getByRole("button", { name: "Sign Out" }).click();
  await expect(page.getByRole("alert")).toContainText("on this device");
  await expect(page.getByText(task.title)).toHaveCount(0);
  await page.context().setOffline(false);
  await page.reload();
  await expect(page.getByLabel("Password")).toBeVisible();
  known = "known-device";
  await login();
  await expect(card).toBeVisible();
  expect(failures).toEqual([]);
});

test("Android unlocks an encrypted account with the sign-in password it just typed", async ({
  page,
}) => {
  test.setTimeout(60000);
  await ready;
  const serverSetup = server.createSetup();
  const registration = client.startRegistration({ password });
  const { registrationRecord, exportKey } = client.finishRegistration({
    ...server.createRegistrationResponse({
      serverSetup,
      userIdentifier: username,
      registrationRequest: registration.registrationRequest,
    }),
    clientRegistrationState: registration.clientRegistrationState,
    password,
  });
  const locked = { ...account, encryption: lockedVault(["password"]) };
  let unlocked = false;
  await bridge(page, (name, args) => {
    expect(JSON.stringify(args ?? {})).not.toContain(password);
    switch (name) {
      case "plugin:reader|restore":
        return { origin };
      case "plugin:reader|start":
        return {
          login: "step",
          credentialResponse: server.startLogin({
            serverSetup,
            userIdentifier: username,
            registrationRecord,
            startLoginRequest: args.credentialRequest,
          }).loginResponse,
          expiresAt: new Date(Date.now() + 30000).toISOString(),
        };
      case "plugin:reader|finish":
        return locked;
      case "plugin:reader|unlock":
        expect(args).toEqual({
          origin,
          owner,
          secret: { kind: "password", exportKey },
          stay: true,
        });
        unlocked = true;
        return { ...account, encryption: privateVault };
      case "plugin:reader|problems":
        return { items: [] };
      case "plugin:reader|sync":
        return {};
      case "plugin:reader|projects":
        return { items: [project], total: 1 };
      default:
        throw new Error(name);
    }
  });
  await page.goto("/");
  await page.getByLabel("Username").fill(username);
  await page.getByLabel("Password").fill(password);
  await page.getByRole("button", { name: "Sign In" }).click();
  await expect.poll(() => unlocked, { timeout: 15000 }).toBe(true);
  await expect(page.getByRole("link", { name: /Lisbon/ })).toBeVisible();
  await expect(page.getByRole("heading", { name: "Unlock Your Data" })).toHaveCount(0);
});

test("Android requires explicit restore review before opening an unproven private vault", async ({
  page,
}) => {
  const calls: string[] = [];
  await bridge(page, (name, args) => {
    calls.push(name);
    switch (name) {
      case "plugin:reader|restore":
        return { ...account, encryption: { ...lockedVault(["recovery_key"]), rollback: true } };
      case "plugin:reader|unlock":
        expect(args).toEqual({
          origin,
          owner,
          secret: { kind: "recovery_key", key: "AAAA-BBBB" },
          stay: true,
          reviewedKey: kid,
          reviewedEpoch: 1,
        });
        return { ...account, encryption: privateVault };
      case "plugin:reader|problems":
        return { items: [] };
      case "plugin:reader|sync":
        return {};
      case "plugin:reader|projects":
        return { items: [project], total: 1 };
      default:
        throw new Error(name);
    }
  });

  await page.goto("/");
  await expect(page.getByRole("heading", { name: "The Server Is Behind" })).toBeVisible();
  expect(calls).toEqual(["plugin:reader|restore"]);
  await page.getByRole("button", { name: "A Backup Was Restored" }).click();
  await page.getByLabel("Recovery Key").fill("AAAA-BBBB");
  expect(calls).toEqual(["plugin:reader|restore"]);
  await page.getByRole("button", { name: "Unlock", exact: true }).click();
  await expect(page.getByRole("link", { name: /Lisbon/ })).toBeVisible();
});

test("Android keeps refusing an unproven vault that cannot be privately reviewed", async ({
  page,
}) => {
  const calls: string[] = [];
  await bridge(page, (name) => {
    calls.push(name);
    if (name === "plugin:reader|restore") return { ...account, encryption: { state: "unproven" } };
    throw new Error(name);
  });
  await page.goto("/");
  await expect(page.getByRole("heading", { name: "Vault Could Not Be Verified" })).toBeVisible();
  await expect(page.getByRole("button", { name: "A Backup Was Restored" })).toHaveCount(0);
  expect(calls).toEqual(["plugin:reader|restore"]);
});

test("Android asks to unlock an encrypted account and reads nothing before", async ({ page }) => {
  test.setTimeout(60000);
  const ways = ["passphrase", "recovery_key"];
  let encryption: object = lockedVault(ways);
  let stay = true;
  let answer: object | undefined = { code: "WRONG_SECRET", message: "private details" };
  const asked: string[] = [];
  const secrets: object[] = [];
  await bridge(page, (name, args) => {
    asked.push(name);
    switch (name) {
      case "plugin:reader|restore":
        return { ...account, encryption };
      case "plugin:reader|unlock":
        secrets.push(args);
        if (answer) return answer;
        encryption = { ...privateVault, stay };
        return { ...account, encryption };
      case "plugin:reader|stay":
        stay = (args as { stay?: boolean }).stay ?? stay;
        encryption = { ...privateVault, stay };
        return {};
      case "plugin:reader|problems":
        return {
          items: [
            {
              code: "SHARE_UNAVAILABLE",
              target: { kind: "project", id: task.id },
              account: "01994860-38b2-7123-8316-78234be12234",
              name: "Robin Diaz",
              title: null,
              count: 1,
            },
            {
              code: "CONTACT_UNAVAILABLE",
              target: { kind: "project", id: project.id },
              account: "01994860-38b2-7123-8316-78234be12235",
              name: "Jordan Lee",
              title: project.title,
              count: 1,
            },
          ],
        };
      case "plugin:reader|sync":
        return {};
      case "plugin:reader|projects":
        return { items: [project], total: 1 };
      default:
        throw new Error(name);
    }
  });
  await page.goto("/");
  await expect(page.getByRole("heading", { name: "Unlock Your Data" })).toBeVisible();
  expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
  await page.getByLabel("Passphrase").fill("wrong words");
  await page.getByLabel("Stay Unlocked on This Phone").uncheck();
  const unlock = page.getByRole("button", { name: "Unlock", exact: true });
  await unlock.click();
  await expect(page.getByRole("alert")).toHaveText(
    "That didn’t unlock your data. Check it and try again."
  );
  await expect(page.getByText("private details")).toHaveCount(0);
  await page.getByRole("button", { name: "Use Your Recovery Key" }).click();
  await expect(page.getByRole("alert")).toHaveCount(0);
  await page.getByLabel("Recovery Key").fill("AAAA-BBBB");
  answer = { code: "ENCRYPTION_ROLLBACK" };
  await unlock.click();
  await expect(page.getByRole("heading", { name: "The Server Is Behind" })).toBeVisible();
  expect(secrets).toEqual([
    { origin, owner, secret: { kind: "passphrase", passphrase: "wrong words" }, stay: false },
    { origin, owner, secret: { kind: "recovery_key", key: "AAAA-BBBB" }, stay: false },
  ]);
  expect(new Set(asked)).toEqual(new Set(["plugin:reader|restore", "plugin:reader|unlock"]));

  await page.getByRole("button", { name: "A Backup Was Restored" }).click();
  await expect(page.getByRole("link", { name: /Lisbon/ })).toHaveCount(0);
  await page.getByLabel("Recovery Key").fill("AAAA-BBBB");
  answer = undefined;
  await unlock.click();
  await expect.poll(() => asked.includes("plugin:reader|projects"), { timeout: 15000 }).toBe(true);
  await expect(page.getByRole("link", { name: /Lisbon/ })).toBeVisible();
  expect(secrets.at(-1)).toMatchObject({ reviewedKey: kid, reviewedEpoch: 1 });
  await expect(
    page.getByText(
      `Couldn’t load a shared project from Robin Diaz (${task.id}). Refresh to try again`
    )
  ).toBeVisible();
  await expect(
    page.getByText(
      `Couldn’t check the key for Jordan Lee. Sharing updates for “${project.title}” are paused. Refresh to try again`
    )
  ).toBeVisible();
  await accountMenu(page).click();
  await page.getByRole("button", { name: "Settings" }).click();
  const settings = page.getByRole("dialog", { name: "Settings" });
  await expect(settings.getByRole("button", { name: /Backup/ })).toHaveCount(2);
  const toggle = settings.getByLabel("Stay Unlocked on This Phone");
  await expect(toggle).toBeChecked();
  await toggle.click();
  await expect(toggle).not.toBeChecked();
  expect(stay).toBe(false);
});

test("Android shows recovery guidance and the missing file after a server restore", async ({
  page,
}) => {
  const notice = { account: null, target: null, name: null, title: null, count: 1 };
  await bridge(page, (name) => {
    switch (name) {
      case "plugin:reader|restore":
        return { ...account, encryption: { ...defaultVault, stay: true } };
      case "plugin:reader|problems":
        return {
          items: [
            { ...notice, code: "WENT_BACK", account: owner },
            { ...notice, code: "FILE_MISSING", title: "Meeting notes.pdf" },
          ],
        };
      case "plugin:reader|sync":
        return {};
      case "plugin:reader|projects":
        return { items: [project], total: 1 };
      default:
        throw new Error(name);
    }
  });
  await page.goto("/");
  await expect(page.getByRole("link", { name: /Lisbon/ })).toBeVisible();
  const notices = page.getByRole("region", { name: "Encryption" });
  await expect(notices).toContainText(
    "Check your tasks, files and sharing before clearing this device’s saved records."
  );
  await expect(notices).toContainText("“Meeting notes.pdf” is missing from the restored records.");
  await expect(notices).toContainText("If you still need the file, attach the original again.");
  await expect(page.getByText("Recover Earlier Copy", { exact: true })).toHaveCount(0);
  await expect(page.getByText("Download Earlier ZIP", { exact: true })).toHaveCount(0);
});

for (const open of [false, true]) {
  test(`Android asks before accepting that an account started over ${open ? "in an open workspace" : "on launch"}`, async ({
    page,
  }) => {
    let startedOver = !open;
    let confirmed = false;
    const asked: string[] = [];
    await bridge(page, (name) => {
      asked.push(name);
      switch (name) {
        case "plugin:reader|restore":
          return startedOver && !confirmed
            ? { ...account, encryption: { state: "started_over" } }
            : account;
        case "plugin:reader|acknowledge_start_over":
          expect(startedOver).toBe(true);
          confirmed = true;
          return account;
        case "plugin:reader|projects":
          return startedOver
            ? confirmed
              ? { items: [], total: 0 }
              : { code: "LOCKED" }
            : { items: [project], total: 1 };
        default:
          throw new Error(name);
      }
    });
    await page.goto("/");
    if (open) {
      await expect(page.getByRole("link", { name: /Lisbon/ })).toBeVisible();
      startedOver = true;
      await page.getByRole("button", { name: "Refresh" }).click();
    }
    await expect(page.getByRole("heading", { name: "Account Started Over" })).toBeVisible();
    await expect(page.getByRole("link", { name: /Lisbon/ })).toHaveCount(0);
    expect(asked).not.toContain("plugin:reader|acknowledge_start_over");
    await page.getByRole("button", { name: "I Started Over" }).click();
    await expect(accountMenu(page)).toBeVisible();
    await expect(page.getByRole("link", { name: /Lisbon/ })).toHaveCount(0);
  });
}

test("Android goes back to the unlock screen when the phone lost the key", async ({ page }) => {
  let locked = false;
  await bridge(page, (name) => {
    const ways = ["recovery_key"];
    switch (name) {
      case "plugin:reader|restore":
        return {
          ...account,
          encryption: locked ? lockedVault(ways) : { ...privateVault, stay: false },
        };
      case "plugin:reader|problems":
        return { items: [] };
      case "plugin:reader|sync":
        return {};
      case "plugin:reader|projects":
        return locked ? { code: "LOCKED" } : { items: [project], total: 1 };
      default:
        throw new Error(name);
    }
  });
  await page.goto("/");
  await expect(page.getByRole("link", { name: /Lisbon/ })).toBeVisible();
  locked = true;
  await page.getByRole("button", { name: "Refresh" }).click();
  await expect(page.getByRole("heading", { name: "Unlock Your Data" })).toBeVisible();
  await expect(page.getByText(project.title)).toHaveCount(0);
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
  const card = page.getByRole("link", { name: /Lisbon/ });
  await card.click();
  await expect(page.getByLabel("Password")).toBeVisible();
  await expect(page.getByText(account.displayName)).toHaveCount(0);
  denied = false;
  signedIn = true;
  await page.goto("/");
  await card.click();
  await expect(page.getByRole("status").filter({ hasText: "Loading" })).toBeVisible();
  await accountMenu(page).click();
  await page.getByRole("button", { name: "Sign Out" }).click();
  delayed.resolve();
  await expect(page.getByLabel("Password")).toBeVisible();
  await expect(page.getByText(task.title)).toHaveCount(0);
});

test.describe("Android account menu", () => {
  test.use({ hasTouch: true, isMobile: true });

  test("fits a long account name and large text, with accessible touch controls and Help", async ({
    page,
  }) => {
    test.setTimeout(60000);
    const displayName = "Casey Chen ".repeat(9).trim();
    const server = "https://milestones-for-the-planning-team.example.com";
    await bridge(page, (name) => {
      switch (name) {
        case "plugin:reader|restore":
          return { ...account, displayName, origin: server };
        case "plugin:reader|projects":
          return { items: [project], total: 1 };
        default:
          throw new Error(name);
      }
    });
    await page.setViewportSize({ width: 320, height: 640 });
    await page.goto("/");
    await page.addStyleTag({ content: "html { font-size: 200%; }" });
    const trigger = accountMenu(page, displayName);
    const target = await trigger.boundingBox();
    expect(target?.height).toBeGreaterThanOrEqual(44);
    expect(target?.width).toBeGreaterThanOrEqual(44);
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(
      320
    );
    await trigger.tap();
    const help = page.getByRole("button", { name: "Help", exact: true });
    const bounds = await help.boundingBox();
    expect(bounds?.height).toBeGreaterThanOrEqual(44);
    expect(bounds?.x).toBeGreaterThanOrEqual(0);
    expect((bounds?.x ?? 0) + (bounds?.width ?? 0)).toBeLessThanOrEqual(320);
    expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
    await help.tap();
    const dialog = page.getByRole("dialog", { name: "Help" });
    await expect(dialog.getByText(/Swipe between columns/)).toBeVisible();
    await expect(dialog.getByText(/pinch to zoom/)).toBeVisible();
    expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
    await page.keyboard.press("Escape");
    await expect(dialog).toHaveCount(0);
    await expect(trigger).toBeFocused();
    await trigger.press("Enter");
    await expect(help).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(help).toBeHidden();
    await trigger.press("Enter");
    await page.getByRole("button", { name: "Settings", exact: true }).tap();
    const settings = page.getByRole("dialog", { name: "Settings" });
    await expect(settings.getByText(server, { exact: true })).toBeVisible();
    await expect(settings.getByText(displayName, { exact: true })).toBeVisible();
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(
      320
    );
  });

  test("previews, cancels and saves shared appearance while offline", async ({ page }) => {
    test.setTimeout(60000);
    await page.emulateMedia({ colorScheme: "dark" });
    await bridge(page, (name) => {
      switch (name) {
        case "plugin:reader|restore":
          return account;
        case "plugin:reader|projects":
          return { items: [project], total: 1 };
        default:
          throw new Error(name);
      }
    });
    const saved = () =>
      page.evaluate(() => JSON.parse(localStorage.getItem("milestones.appearance") ?? "null"));
    const html = page.locator("html");
    await page.goto("/");
    await expect(html).toHaveAttribute("data-theme", "System");
    const dark = await html.evaluate((root) => getComputedStyle(root).backgroundColor);
    await page.emulateMedia({ colorScheme: "light" });
    await expect(html).not.toHaveCSS("background-color", dark);
    const card = page.getByRole("link", { name: /Lisbon/ });
    const compact = await card.evaluate((element) => getComputedStyle(element).paddingTop);
    await page.context().setOffline(true);
    await expect(page.getByText(/offline/i)).toBeVisible();
    const settings = page.getByRole("dialog", { name: "Settings" });
    const open = async () => {
      await accountMenu(page).tap();
      await page.getByRole("button", { name: "Settings", exact: true }).tap();
    };
    const theme = settings.getByLabel("Theme");
    const density = settings.getByLabel("Density");
    await open();
    await expect(settings.getByRole("button", { name: /Backup/ })).toHaveCount(0);
    await expect(theme).toHaveValue("System");
    await expect(density).toHaveValue("Compact");
    await theme.selectOption("Dark");
    await density.selectOption("Comfortable");
    await expect(html).toHaveCSS("color-scheme", "dark");
    await expect(html).toHaveCSS("background-color", dark);
    await expect(card).not.toHaveCSS("padding-top", compact);
    expect(await saved()).toBeNull();
    expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
    await settings.getByRole("button", { name: "Cancel" }).tap();
    await expect(html).toHaveAttribute("data-theme", "System");
    await expect(card).toHaveCSS("padding-top", compact);
    expect(await saved()).toBeNull();
    await open();
    await theme.selectOption("Light");
    await page.emulateMedia({ colorScheme: "dark" });
    await expect(html).toHaveCSS("color-scheme", "light");
    await density.selectOption("Comfortable");
    await settings.getByRole("button", { name: "Done" }).tap();
    expect(await saved()).toEqual({ theme: "Light", density: "Comfortable" });
    await page.context().setOffline(false);
    await page.reload();
    await expect(html).toHaveCSS("color-scheme", "light");
    await expect(card).not.toHaveCSS("padding-top", compact);
    await open();
    await theme.selectOption("Dark");
    await settings.getByRole("button", { name: "Close Settings" }).tap();
    await expect(html).toHaveCSS("color-scheme", "light");
    expect(await saved()).toEqual({ theme: "Light", density: "Comfortable" });
  });
});

const scope = { origin, owner, project: project.id, task: task.id };

function details({ id, title, status, revision } = task) {
  return { id, title, status, revision, description: "Check the timetable", priority: "medium" };
}

async function openEditor(page: Page) {
  await page.goto("/");
  await page.getByRole("link", { name: /Lisbon/ }).click();
  await page.getByRole("button", { name: /Edit Task Details for Book the train/ }).click();
  const dialog = page.getByRole("dialog", { name: "Task Details" });
  const status = dialog.getByRole("combobox", { name: "Status" });
  const save = dialog.getByRole("button", { name: "Save Changes" });
  const refresh = dialog.getByRole("button", { name: "Refresh" });
  await expect(dialog.getByRole("button", { name: "Mark Done" })).toBeVisible();
  await status.selectOption("done");
  return { dialog, status, save, refresh };
}

test("Android opens imported Taskies entries from the fixed read-only task bridge", async ({
  page,
}) => {
  const link = { server: "https://taskies.example.org", id: "original-task", entryCount: 1 };
  const timeReads: string[] = [];
  await bridge(page, (name, args) => {
    switch (name) {
      case "plugin:reader|restore":
        return account;
      case "plugin:reader|projects":
        return { items: [project], total: 1 };
      case "plugin:reader|tasks":
        return { items: [task], total: 1 };
      case "plugin:reader|task":
        return details(task);
      case "plugin:reader|taskies_time_links":
        expect(args).toEqual(scope);
        timeReads.push(name);
        return { links: [link] };
      case "plugin:reader|taskies_time_entries":
        expect(args).toEqual({ ...scope, server: link.server, id: link.id });
        timeReads.push(name);
        return {
          entries: [
            {
              id: "session",
              startedAt: 1_000,
              endedAt: 101_500,
              pausedAt: null,
              pausedMs: 200,
              note: "Travel planning",
              elapsedMs: 100_300,
              createdAt: 1_000,
              updatedAt: 101_500,
            },
          ],
        };
      default:
        throw new Error(name);
    }
  });
  const { dialog } = await openEditor(page);
  expect(timeReads).toEqual([]);
  await dialog.getByText("Taskies Time", { exact: true }).click();
  const imported = dialog.getByText("Imported Taskies Time (1)", { exact: true });
  await expect(imported).toBeVisible();
  expect(timeReads).toEqual(["plugin:reader|taskies_time_links"]);
  await imported.click();
  await expect(dialog.getByText("Travel planning", { exact: true })).toBeVisible();
  await expect(dialog.getByText("0h 1m 40.3s elapsed", { exact: false })).toBeVisible();
  await page.context().setOffline(true);
  await expect(dialog.getByText("Travel planning", { exact: true })).toHaveCount(0);
  expect(timeReads).toEqual([
    "plugin:reader|taskies_time_links",
    "plugin:reader|taskies_time_entries",
  ]);
});

test("Android reviews a conflict and only saves the draft on explicit confirmation", async ({
  page,
}) => {
  test.setTimeout(60000);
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
      case "plugin:reader|patch":
        writes.push(args);
        if (writes.length === 1) return { code: "CONFLICT", message: "private details" };
        await delayed.promise;
        current = { ...current, status: "done", revision: "9007199254740995" };
        return details(current);
      case "plugin:reader|task":
        expect(args).toEqual(scope);
        if (!writes.length) return details(current);
        current = {
          ...current,
          title: "Book tickets",
          status: "todo",
          revision: "9007199254740994",
        };
        return details(current);
      default:
        throw new Error(name);
    }
  });
  const { dialog, status, save, refresh } = await openEditor(page);
  await page.context().setOffline(true);
  await expect(dialog.getByRole("status")).toContainText("Offline");
  await expect(save).toBeDisabled();
  await page.context().setOffline(false);
  await expect(refresh).toBeEnabled();
  await expect(save).toHaveCount(0);
  await expect(status).toBeDisabled();
  await refresh.click();
  await expect(status).toHaveValue("done");
  await expect(save).toBeEnabled();
  expect(writes).toEqual([]);
  await save.click();
  await expect(dialog.getByRole("alert")).toContainText("The task changed");
  await expect(dialog).not.toContainText("private details");
  await expect(status).toBeDisabled();
  await refresh.click();
  await expect(dialog.getByRole("status")).toContainText("Todo");
  await expect(dialog.getByRole("textbox", { name: "Task Title" })).toHaveValue("Book tickets");
  await expect(status).toHaveValue("done");
  expect(writes).toEqual([{ ...scope, patch: { status: "done" }, revision: task.revision }]);
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
  await save.click();
  await expect(dialog.getByRole("button", { name: "Saving…" })).toBeDisabled();
  await page.keyboard.press("Escape");
  await expect(dialog).toBeVisible();
  delayed.resolve();
  await expect(dialog).toHaveCount(0);
  await expect(
    page.getByRole("button", { name: "Edit Task Details for Book tickets" })
  ).toBeVisible();
  expect(writes).toEqual([
    { ...scope, patch: { status: "done" }, revision: task.revision },
    { ...scope, patch: { status: "done" }, revision: "9007199254740994" },
  ]);
});

test("Android edits all four fields and verifies an uncertain save without replay", async ({
  page,
}) => {
  const writes: object[] = [];
  let current = details();
  const patch = {
    title: "Reserve tickets",
    description: "",
    priority: "urgent",
    status: "done",
  } as const;
  await bridge(page, (name, args) => {
    switch (name) {
      case "plugin:reader|restore":
        return account;
      case "plugin:reader|projects":
        return { items: [project], total: 1 };
      case "plugin:reader|tasks":
        return { items: [task], total: 1 };
      case "plugin:reader|task":
        expect(args).toEqual(scope);
        return current;
      case "plugin:reader|patch":
        writes.push(args);
        current = { ...current, ...patch, revision: "9007199254740994" };
        return { code: "UNAVAILABLE" };
      default:
        throw new Error(name);
    }
  });
  const { dialog, save, refresh } = await openEditor(page);
  const title = dialog.getByRole("textbox", { name: "Task Title" });
  const description = dialog.getByRole("textbox", { name: "Description" });
  const priority = dialog.getByRole("combobox", { name: "Priority" });
  await expect(title).toHaveValue(task.title);
  await expect(description).toHaveValue("Check the timetable");
  await expect(priority).toHaveValue("medium");
  await title.fill(" ");
  await save.click();
  await expect(dialog.getByRole("alert")).toContainText("Enter a title");
  expect(writes).toEqual([]);
  await title.fill("  Reserve tickets  ");
  await description.fill("");
  await priority.selectOption("urgent");
  await save.click();
  await expect(dialog.getByRole("alert")).toContainText("Couldn’t confirm the save");
  await refresh.click();
  await expect(dialog.getByRole("status")).toContainText("Your edits are already saved.");
  await expect(save).toBeDisabled();
  expect(writes).toEqual([{ ...scope, revision: task.revision, patch }]);
});

test("Android saves a heavily escaped description at the planning text limit", async ({ page }) => {
  const text = `é${'"'.repeat(64 * 1024 - 2)}`;
  const expected = { description: text, status: "done" };
  let writes = 0;
  await bridge(page, (name, args) => {
    switch (name) {
      case "plugin:reader|restore":
        return account;
      case "plugin:reader|projects":
        return { items: [project], total: 1 };
      case "plugin:reader|tasks":
        return { items: [task], total: 1 };
      case "plugin:reader|task":
        return details();
      case "plugin:reader|patch": {
        writes++;
        const { patch, ...request } = args;
        expect(request).toEqual({ ...scope, revision: task.revision });
        expect(JSON.stringify(patch) === JSON.stringify(expected)).toBe(true);
        expect(new TextEncoder().encode(JSON.stringify(patch)).byteLength).toBeGreaterThan(
          128 * 1024
        );
        return { ...details(), ...expected, revision: "9007199254740994" };
      }
      default:
        throw new Error(name);
    }
  });
  const { dialog, save } = await openEditor(page);
  const description = dialog.getByRole("textbox", { name: "Description" });
  await description.fill(`${text}a`);
  await save.click();
  await expect(dialog.getByRole("alert")).toContainText("Use at most 64 KiB of UTF-8 text");
  expect(writes).toBe(0);
  await description.fill(text);
  await save.click();
  await expect(dialog).toHaveCount(0);
  expect(writes).toBe(1);
});

test("Android hides an offline snapshot when a cancelled details read clears the session", async ({
  page,
}) => {
  const pending = Promise.withResolvers<{ code: string }>();
  let reading = false;
  await bridge(page, (name) => {
    switch (name) {
      case "plugin:reader|restore":
        return account;
      case "plugin:reader|projects":
        return { items: [project], total: 1 };
      case "plugin:reader|tasks":
        return { items: [task], total: 1 };
      case "plugin:reader|task":
        reading = true;
        return pending.promise;
      default:
        throw new Error(name);
    }
  });
  await page.goto("/");
  await page.getByRole("link", { name: /Lisbon/ }).click();
  await page.getByRole("button", { name: /Edit Task Details for Book the train/ }).click();
  await expect.poll(() => reading).toBe(true);
  await page.context().setOffline(true);
  const dialog = page.getByRole("dialog", { name: "Task Details" });
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByText(task.title)).toBeVisible();
  pending.resolve({ code: "DENIED" });
  await expect(page.getByText(task.title)).toHaveCount(0);
  await expect(page.getByText(account.displayName)).toHaveCount(0);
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
      case "plugin:reader|patch":
        writes++;
        return { ...details(), id: project.id, status: "done", revision: "9007199254740994" };
      case "plugin:reader|task":
        reads++;
        if (reads === 1) return details();
        if (reads === 2) return { ...details(), revision: 1 };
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
      case "plugin:reader|patch":
        writes++;
        return pending.promise;
      case "plugin:reader|task":
        expect(args).toEqual(scope);
        reviews++;
        return details();
      default:
        throw new Error(name);
    }
  });
  const { dialog, status, save, refresh } = await openEditor(page);
  async function foreground() {
    const check = Promise.withResolvers<unknown>();
    verification = check.promise;
    await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
    await expect(
      page.getByRole("status").filter({ hasText: "Checking your session" })
    ).toBeVisible();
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
  expect(reviews).toBe(2);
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
        case "plugin:reader|task":
          return details();
        default:
          throw new Error(name);
      }
    });
    await openEditor(page);
    current = { ...account, ...change, displayName: "New Account" };
    await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
    await expect(accountMenu(page, current.displayName)).toBeVisible();
    await expect(page.locator("dialog")).toHaveCount(0);
    await expect(page.getByText(task.title)).toHaveCount(0);
  });
}

async function signal(page: Page, detail: object) {
  await page.evaluate((detail) => {
    window.dispatchEvent(new CustomEvent("changes", { detail }));
  }, detail);
}

function stream(page: Page) {
  return page.evaluate(() =>
    (
      window as Window &
        typeof globalThis & {
          stream: () => { generation?: string; bindings: number; watches: number };
        }
    ).stream()
  );
}

test("Android catches the initial read race and resumes a single channel after reconnect", async ({
  page,
}) => {
  let reads = 0;
  let next = project;
  let authorized = true;
  const first = Promise.withResolvers<void>();
  await bridge(page, async (name) => {
    if (name === "plugin:reader|restore") return authorized ? account : { origin };
    if (name !== "plugin:reader|projects") throw new Error(name);
    const row = next;
    if (++reads === 1) await first.promise;
    return { items: [row], total: 1 };
  });
  await page.goto("/");
  await expect.poll(() => reads).toBe(1);
  await expect.poll(() => stream(page)).toMatchObject({ bindings: 1, watches: 1 });
  const initial = await stream(page);
  next = { ...project, title: "Updated while loading" };
  await signal(page, { cursor: "9007199254740992" });
  first.resolve();
  await expect(page.getByText(next.title)).toBeVisible();
  expect(reads).toBe(2);

  await signal(page, { code: "RETRY" });
  await expect.poll(() => stream(page)).toMatchObject({ bindings: 1, watches: 2 });
  await signal(page, { generation: initial.generation, code: "DENIED" });
  await signal(page, { cursor: "9007199254740992" });
  await signal(page, { cursor: "9223372036854775808" });
  await signal(page, { cursor: 123 });
  await page.evaluate(
    () => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)))
  );
  expect(reads).toBe(2);
  next = { ...project, title: "Changed on web" };
  await signal(page, { cursor: "9007199254740993" });
  await expect(page.getByText(next.title)).toBeVisible();
  expect(reads).toBe(3);
  authorized = false;
  await signal(page, { code: "DENIED" });
  await expect(page.getByLabel("Password")).toBeVisible();
  await expect(page.getByText(account.displayName)).toHaveCount(0);
});

test("Android defers live page reads through a draft, background verification and uncertain save", async ({
  page,
}) => {
  let reads = 0;
  const writes: object[] = [];
  let latest = task;
  const pending = Promise.withResolvers<{ code: string }>();
  await bridge(page, async (name, args) => {
    if (name === "plugin:reader|restore") return account;
    if (name === "plugin:reader|projects") return { items: [project], total: 1 };
    if (name === "plugin:reader|tasks") {
      reads++;
      return { items: [latest], total: 1 };
    }
    if (name === "plugin:reader|task") return details(latest);
    if (name === "plugin:reader|patch") {
      writes.push(args);
      return pending.promise;
    }
    throw new Error(name);
  });
  const { dialog, status, save } = await openEditor(page);
  const old = await stream(page);
  await signal(page, { cursor: "0" });
  await page.evaluate(() =>
    window.dispatchEvent(new PageTransitionEvent("pagehide", { persisted: true }))
  );
  await expect(page.getByText(account.displayName)).toHaveCount(0);
  await expect(dialog).toHaveCount(0);
  await expect.poll(async () => (await stream(page)).generation).toBeUndefined();
  await page.evaluate(() =>
    window.dispatchEvent(new PageTransitionEvent("pageshow", { persisted: true }))
  );
  await expect.poll(() => stream(page)).toMatchObject({ bindings: 1, watches: 2 });
  await signal(page, { generation: old.generation, code: "DENIED" });
  await expect(status).toHaveValue("done");
  await save.click();
  await expect.poll(() => writes.length).toBe(1);
  latest = { ...task, title: "Updated elsewhere", revision: "9007199254740994" };
  await signal(page, { cursor: "1" });
  await signal(page, { cursor: "2" });
  pending.resolve({ code: "UNAVAILABLE" });
  await expect(dialog.getByRole("alert")).toContainText("Couldn’t confirm");
  await expect(status).toHaveValue("done");
  expect(reads).toBe(1);
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await expect(page.getByRole("heading", { name: latest.title })).toBeVisible();
  expect(reads).toBe(2);
  expect(writes).toEqual([{ ...scope, patch: { status: "done" }, revision: task.revision }]);
});

test("Android keeps manual refresh available after a rejected channel binding", async ({
  page,
}) => {
  await page.addInitScript(() => Object.assign(window, { rejectBind: true }));
  let row = project;
  await bridge(page, (name) => {
    if (name === "plugin:reader|restore") return account;
    if (name === "plugin:reader|projects") return { items: [row], total: 1 };
    throw new Error(name);
  });
  await page.goto("/");
  await expect(page.getByText("Live updates unavailable.", { exact: false })).toBeVisible();
  row = { ...row, title: "Manual change" };
  await page.getByRole("button", { name: "Refresh" }).click();
  await expect(page.getByText(row.title)).toBeVisible();
  expect(await stream(page)).toMatchObject({ bindings: 1, watches: 0 });
});

test("Android keeps the draft when the stream alone is denied and stops reconnecting", async ({
  page,
}) => {
  const check = Promise.withResolvers<typeof account>();
  let restores = 0;
  let latest = task;
  await bridge(page, (name) => {
    if (name === "plugin:reader|restore") return ++restores === 1 ? account : check.promise;
    if (name === "plugin:reader|projects") return { items: [project], total: 1 };
    if (name === "plugin:reader|tasks") return { items: [latest], total: 1 };
    if (name === "plugin:reader|task") return details(latest);
    throw new Error(name);
  });
  const { dialog, status, save } = await openEditor(page);
  await signal(page, { code: "DENIED" });
  await expect(page.getByRole("status").filter({ hasText: "Checking your session" })).toBeVisible();
  await expect(page.getByText(account.displayName)).toHaveCount(0);
  await expect(page.getByText(task.title)).toHaveCount(0);
  await expect(dialog).toHaveCount(0);
  check.resolve(account);
  await expect(status).toHaveValue("done");
  await expect(save).toBeEnabled();
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await expect(page.getByText("Live updates unavailable.", { exact: false })).toBeVisible();
  await expect(page.getByRole("heading", { name: task.title })).toBeVisible();
  latest = { ...task, title: "Manual change" };
  await page.getByRole("button", { name: "Refresh" }).click();
  await expect(page.getByRole("heading", { name: latest.title })).toBeVisible();
  expect(await stream(page)).toMatchObject({ bindings: 1, watches: 1 });
  expect(restores).toBe(2);
});

test("Android filters projects by goal and keeps an uncertain quick-add draft for review", async ({
  page,
}) => {
  const goal = {
    id: "01994860-38b2-7123-8316-78234be12233",
    title: "Travel",
    color: [15, 118, 110],
  };
  const created: typeof task = { ...task, title: "Book a hotel", status: "todo", end: null };
  const calls: object[] = [];
  const malformed = Promise.withResolvers<{ code: string }>();
  let verification: Promise<unknown> = Promise.resolve(account);
  let tasks = [task];
  await bridge(page, (name, args) => {
    switch (name) {
      case "plugin:reader|restore":
        return verification;
      case "plugin:reader|goals":
        expect(args).toEqual({ origin, owner, offset: 0 });
        return { items: [goal], total: 1 };
      case "plugin:reader|projects":
        expect(args).toEqual({ origin, owner, offset: 0 });
        return {
          items: [
            { ...project, end: "2000-01-02", goalId: goal.id },
            { ...project, id: task.id, title: "Paint the Hall" },
          ],
          total: 2,
        };
      case "plugin:reader|tasks":
        expect(args.project).toBe(project.id);
        return { items: tasks, total: tasks.length };
      case "plugin:reader|create":
        calls.push(args);
        if (calls.length === 1) return malformed.promise;
        tasks = [created];
        return created;
      default:
        throw new Error(name);
    }
  });
  await page.goto("/");
  await page.getByRole("link", { name: "All Goals" }).click();
  await page.getByRole("link", { name: new RegExp(`^${goal.title}`) }).click();
  await expect(page.getByRole("heading", { name: goal.title })).toBeAttached();
  await expect(page.getByRole("link", { name: /Lisbon.*Overdue/ })).toBeVisible();
  await expect(page.getByRole("link", { name: /Paint the Hall/ })).toHaveCount(0);
  await page.getByRole("link", { name: /Lisbon/ }).click();
  await page.getByRole("button", { name: "New Task" }).click();
  await page.getByLabel("Task Name").fill(created.title);
  await page.getByRole("button", { name: "Create Task" }).click();
  await expect.poll(() => calls.length).toBe(1);
  const check = Promise.withResolvers<unknown>();
  verification = check.promise;
  await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
  await expect(page.getByRole("status").filter({ hasText: "Checking your session" })).toBeVisible();
  await expect(page.getByLabel("Task Name")).toHaveCount(0);
  // Native revision validation can fail with INVALID after the server commits.
  malformed.resolve({ code: "INVALID" });
  check.resolve(account);
  await expect(page.getByRole("alert")).toContainText("Couldn’t confirm the save");
  await expect(page.getByLabel("Task Name")).toHaveValue(created.title);
  await expect(page.getByRole("button", { name: "Create Task" })).toHaveCount(0);
  await page.getByRole("button", { name: "Review Tasks", exact: true }).click();
  await page.getByRole("button", { name: "Review Task Draft" }).click();
  await expect(page.getByLabel("Task Name")).toHaveValue(created.title);
  expect(calls).toEqual([{ origin, owner, project: project.id, title: created.title }]);
  await page.getByRole("button", { name: "Create Again" }).click();
  await expect(page.getByRole("heading", { name: created.title })).toBeVisible();
  expect(calls).toHaveLength(2);
});

test("Android creates goals and projects in the current planning scope", async ({ page }) => {
  const goal = {
    id: "01994860-38b2-7123-8316-78234be12233",
    title: "Travel",
    color: [15, 118, 110],
  };
  const goals: (typeof goal)[] = [];
  const projects: object[] = [];
  const writes: object[] = [];
  await bridge(page, (name, args) => {
    switch (name) {
      case "plugin:reader|restore":
        return account;
      case "plugin:reader|goals":
        return { items: goals, total: goals.length };
      case "plugin:reader|projects":
        return { items: projects, total: projects.length };
      case "plugin:reader|tasks":
        return { items: [], total: 0 };
      case "plugin:reader|create_goal":
        writes.push(args);
        goals.push(goal);
        return { id: goal.id, title: goal.title, revision: "1" };
      case "plugin:reader|create_project": {
        writes.push(args);
        const row = {
          ...project,
          id: `01994860-38b2-7123-8316-78234be1224${projects.length}`,
          title: args.title,
          goalId: args.goalId ?? null,
        };
        projects.push(row);
        const { id, title, end, goalId } = row;
        return { id, title, end, goalId, revision: "1", status: "open" };
      }
      default:
        throw new Error(name);
    }
  });
  await page.goto("/");
  async function add(kind: "Goal" | "Project", title: string) {
    await page.getByLabel(`${kind} Name`).fill(title);
    await page.getByRole("button", { name: `Create ${kind}` }).click();
    await expect(page.getByRole("dialog")).toHaveCount(0);
    await expect(page.getByRole("heading", { name: title, level: 1 })).toBeAttached();
  }
  await page.getByRole("button", { name: "New", exact: true }).click();
  await page.getByRole("button", { name: "New Project" }).click();
  await add("Project", "Personal");
  await page.getByRole("link", { name: "Back" }).click();
  await page.getByRole("link", { name: "All Goals" }).click();
  await expect(page.getByRole("region", { name: "No Goal" })).toContainText("Personal");
  await page.getByRole("button", { name: "New Goal" }).click();
  await add("Goal", goal.title);
  await page.getByRole("button", { name: "New Project" }).click();
  await add("Project", project.title);
  await page.getByRole("link", { name: "Back" }).click();
  await expect(page.getByRole("link", { name: project.title })).toBeVisible();
  await expect(page.getByRole("link", { name: "Personal" })).toHaveCount(0);
  expect(writes).toEqual([
    { origin, owner, title: "Personal" },
    { origin, owner, title: goal.title },
    { origin, owner, title: project.title, goalId: goal.id },
  ]);
});

test("Android preserves an uncertain project draft through reconnect and scoped review", async ({
  page,
  context,
}) => {
  const check = Promise.withResolvers<typeof account>();
  const reload = Promise.withResolvers<void>();
  const saved = Promise.withResolvers<void>();
  const goal = {
    id: "01994860-38b2-7123-8316-78234be12233",
    title: "Travel",
    color: [15, 118, 110],
  };
  const writes: object[] = [];
  let restores = 0;
  let created = false;
  await bridge(page, async (name, args) => {
    switch (name) {
      case "plugin:reader|restore":
        return ++restores === 2 ? check.promise : account;
      case "plugin:reader|goals":
        return { items: [goal], total: 1 };
      case "plugin:reader|projects":
        if (restores === 2) await reload.promise;
        return created
          ? { items: [{ ...project, goalId: goal.id }], total: 1 }
          : { items: [], total: 0 };
      case "plugin:reader|create_project":
        writes.push(args);
        await saved.promise;
        created = true;
        return {
          id: project.id,
          title: project.title,
          end: null,
          goalId: null,
          status: "open",
          revision: "1",
        };
      default:
        throw new Error(name);
    }
  });
  await page.goto("/");
  await page.getByRole("link", { name: "All Goals" }).click();
  await page.getByRole("link", { name: new RegExp(`^${goal.title}`) }).click();
  await page.getByRole("button", { name: "New Project" }).click();
  const input = page.getByLabel("Project Name");
  await input.fill(project.title);
  await context.setOffline(true);
  await expect(input).toBeDisabled();
  await page.locator("dialog form").evaluate((form: HTMLFormElement) => form.requestSubmit());
  await context.setOffline(false);
  await expect(page.getByRole("status").filter({ hasText: "Checking" })).toBeVisible();
  check.resolve(account);
  await expect(input).toHaveValue(project.title);
  const submit = page.getByRole("button", { name: "Create Project" });
  await expect(submit).toBeDisabled();
  reload.resolve();
  await submit.click();
  await expect.poll(() => writes.length).toBe(1);
  await page.locator("dialog form").evaluate((form: HTMLFormElement) => form.requestSubmit());
  saved.resolve();
  await expect(page.getByRole("alert")).toContainText("Couldn’t confirm the save.");
  await page.getByRole("button", { name: "Review Projects", exact: true }).click();
  await expect(page.getByRole("link", { name: project.title })).toBeVisible();
  await page.getByRole("link", { name: "Back" }).click();
  await expect(page.getByRole("button", { name: "New Goal" })).toBeVisible();
  await page.getByRole("link", { name: new RegExp(`^${goal.title}`) }).click();
  await page.getByRole("button", { name: "Review Project Draft" }).click();
  await expect(input).toHaveValue(project.title);
  await expect(page.getByRole("button", { name: "Create Again" })).toBeEnabled();
  expect(writes).toEqual([{ origin, owner, title: project.title, goalId: goal.id }]);
});

test("Android edits Goal and Project details in scope and keeps a long heading on screen", async ({
  page,
}) => {
  let goal = { id: project.id, title: "Travel", description: "", revision: "9007199254740993" };
  let mirror = { ...project, description: "Original", revision: goal.revision };
  const writes: object[] = [];
  const longTitle = "Lisbon".repeat(26);
  await bridge(page, (name, args) => {
    switch (name) {
      case "plugin:reader|restore":
        return account;
      case "plugin:reader|goals":
        return { items: [{ id: goal.id, title: goal.title, color: [15, 118, 110] }], total: 1 };
      case "plugin:reader|projects":
        return { items: [{ ...project, title: mirror.title, goalId: goal.id }], total: 1 };
      case "plugin:reader|tasks":
        return { items: [], total: 0 };
      case "plugin:reader|goal_details":
        if (args.patch) {
          writes.push(args);
          goal = {
            ...goal,
            title: "Travel Plans",
            description: "Summer",
            revision: "9007199254740994",
          };
        }
        return goal;
      case "plugin:reader|project_details": {
        if (args.patch) {
          writes.push(args);
          mirror = { ...mirror, title: longTitle, description: "", revision: "9007199254740994" };
        }
        const { id, title, description, revision } = mirror;
        return { id, title, description, revision };
      }
      default:
        throw new Error(name);
    }
  });
  await page.goto("/");
  await page.getByRole("link", { name: "All Goals" }).click();
  await page.getByRole("link", { name: new RegExp(`^${goal.title}`) }).click();
  await page.getByRole("button", { name: "Edit Goal" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Goal Title").fill("Travel Plans");
  await dialog.getByLabel("Description").fill("Summer");
  await dialog.getByRole("button", { name: "Save Changes" }).click();
  await expect(page.getByRole("heading", { name: "Travel Plans" })).toBeAttached();

  await page.getByRole("link", { name: project.title }).click();
  await page.getByRole("button", { name: "Edit Project" }).click();
  await dialog.getByLabel("Project Title").fill(longTitle);
  await dialog.getByLabel("Description").fill("");
  await dialog.getByRole("button", { name: "Save Changes" }).click();
  const heading = page.locator(".mobile-header").getByText(longTitle);
  await expect(heading).toBeVisible();
  expect(
    await heading.evaluate((element) => element.getBoundingClientRect().right)
  ).toBeLessThanOrEqual(360);
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(360);
  await page.getByRole("link", { name: "Back" }).click();
  await expect(page.getByRole("heading", { name: "Travel Plans" })).toBeAttached();
  expect(writes).toEqual([
    {
      origin,
      owner,
      entry: goal.id,
      revision: "9007199254740993",
      patch: { title: "Travel Plans", description: "Summer" },
    },
    {
      origin,
      owner,
      entry: project.id,
      revision: "9007199254740993",
      patch: { title: longTitle, description: "" },
    },
  ]);
});

test("Android reviews Project edits after reconnect and hides them after a late denial", async ({
  page,
  context,
}) => {
  const write = Promise.withResolvers<unknown>();
  const check = Promise.withResolvers<typeof account>();
  const latest = {
    id: project.id,
    title: project.title,
    description: "Current",
    revision: "9007199254740993",
  };
  const writes: object[] = [];
  let restores = 0;
  let reads = 0;
  let denied = false;
  await bridge(page, (name, args) => {
    switch (name) {
      case "plugin:reader|restore":
        if (denied) return { code: "DENIED" };
        return ++restores === 3 ? check.promise : account;
      case "plugin:reader|projects":
        return { items: [project], total: 1 };
      case "plugin:reader|tasks":
        return { items: [], total: 0 };
      case "plugin:reader|project_details":
        if (args.patch) {
          writes.push(args);
          return write.promise;
        }
        return ++reads === 1
          ? latest
          : { ...latest, title: "By Another Client", revision: "9007199254740994" };
      default:
        throw new Error(name);
    }
  });
  await page.goto("/");
  await page.getByRole("link", { name: project.title }).click();
  await page.getByRole("button", { name: "Edit Project" }).click();
  const dialog = page.getByRole("dialog", { name: "Project Details" });
  const title = dialog.getByLabel("Project Title");
  const save = dialog.getByRole("button", { name: "Save Changes" });
  await title.fill("My Draft");
  await context.setOffline(true);
  await expect(title).toBeDisabled();
  await page.locator("dialog form").evaluate((form: HTMLFormElement) => form.requestSubmit());
  await context.setOffline(false);
  await expect(title).toHaveValue("My Draft");
  await expect(save).toHaveCount(0);
  await dialog.getByRole("button", { name: "Refresh" }).click();
  await expect(dialog.getByRole("status")).toContainText("By Another Client");
  await expect(title).toHaveValue("My Draft");
  await save.click();
  await expect.poll(() => writes.length).toBe(1);

  await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
  await expect(page.getByRole("status").filter({ hasText: "Checking your session" })).toBeVisible();
  check.resolve(account);
  await expect(dialog.getByRole("button", { name: "Saving…" })).toBeDisabled();
  denied = true;
  write.resolve({ code: "DENIED" });
  await expect(page.getByRole("alert")).toContainText("Your session ended");
  await expect(title).toHaveCount(0);
  await expect(page.getByText(account.displayName)).toHaveCount(0);
  expect(reads).toBe(2);
  expect(writes).toEqual([
    {
      origin,
      owner,
      entry: project.id,
      revision: "9007199254740994",
      patch: { title: "My Draft" },
    },
  ]);
});

const board = {
  id: "01994860-38b2-7123-8316-78234be12236",
  projectId: project.id,
  title: "Trip Board",
};

async function openBoard(
  page: Page,
  read: () => unknown,
  move: (input: object) => unknown,
  restore: () => unknown = () => account
) {
  const args = { origin, owner, project: project.id };
  await bridge(page, (name, input) => {
    switch (name) {
      case "plugin:reader|restore":
        return restore();
      case "plugin:reader|projects":
        return { items: [project], total: 1 };
      case "plugin:reader|tasks":
        return { items: [task], total: 1 };
      case "plugin:reader|views":
        expect(input).toEqual(args);
        return savedView(board, "board");
      case "plugin:reader|board":
        expect(input).toEqual({ ...args, view: board.id });
        return read();
      case "plugin:reader|move":
        return move(input);
      default:
        throw new Error(name);
    }
  });
  await page.goto("/");
  await page.getByRole("link", { name: /Lisbon/ }).click();
  await page.getByRole("link", { name: board.title }).click();
  return page.getByRole("button", { name: `Move ${task.title}`, exact: true });
}

async function center(locator: Locator) {
  const box = await locator.boundingBox();
  if (!box) throw new Error("Missing touch target");
  return { x: box.x + box.width / 2, y: box.y + box.height / 2 };
}

test.describe("Android Board touch", () => {
  test.use({ hasTouch: true, isMobile: true });
  test("scrolls normally until a card is held, then crosses lanes and moves only on drop", async ({
    page,
    context,
  }) => {
    const peers = Array.from({ length: 14 }, (_, index) => ({
      ...task,
      id: `01994860-38b2-7123-8316-78234be${(12300 + index).toString()}`,
      title: `Task ${index}`,
      status: "todo",
    }));
    const view = { ...board, revision: "9007199254740995" };
    const latest = { ...board, revision: "9007199254740996" };
    const writes: object[] = [];
    await openBoard(
      page,
      () => ({
        view: writes.length ? latest : view,
        items: [...peers, { ...task, status: writes.length ? "done" : task.status }],
        limits: [],
      }),
      (args) => {
        writes.push(args);
        return latest;
      }
    );
    const session = await context.newCDPSession(page);
    async function touch(
      type: "touchStart" | "touchMove" | "touchEnd" | "touchCancel",
      point?: { x: number; y: number }
    ) {
      await session.send("Input.dispatchTouchEvent", { type, touchPoints: point ? [point] : [] });
    }

    const todo = page.getByRole("region", { name: "Todo" });
    const progress = page.getByRole("region", { name: "In Progress" });
    const done = page.getByRole("region", { name: "Done" });
    const card = progress.getByText(task.title, { exact: true });
    const preview = page.locator(".drag-preview");
    const scroller = page.locator(".board");

    async function expectSnap(lane: Locator) {
      await expect
        .poll(() =>
          lane.evaluate((column) => {
            const board = column.closest(".board");
            if (!board) throw new Error("Missing Board");
            return Math.abs(
              column.getBoundingClientRect().left - board.getBoundingClientRect().left
            );
          })
        )
        .toBeLessThanOrEqual(1);
    }

    async function hit(target: Locator) {
      const point = await center(target);
      expect(
        await target.evaluate(
          (element, { x, y }) => element.contains(document.elementFromPoint(x, y)),
          point
        )
      ).toBe(true);
      return point;
    }

    async function holdCard() {
      await expectSnap(progress);
      const point = await hit(card);
      await touch("touchStart", point);
      await expect(preview).toHaveText(task.title);
      return point;
    }

    async function dragToDone(y: number) {
      const frame = await scroller.boundingBox();
      if (!frame) throw new Error("Missing Board");
      await touch("touchMove", { x: frame.x + frame.width - 12, y });
      await expectSnap(done);
      await expect(done.getByRole("heading")).toBeInViewport({ ratio: 0.9 });
    }

    const first = todo.locator(".task-card").first();
    await expect(first).toBeInViewport();
    const { y } = await center(first);
    await scroller.evaluate((element) => {
      element.addEventListener("scrollend", () => element.setAttribute("data-swipe-ended", ""), {
        once: true,
      });
    });
    const frame = await scroller.boundingBox();
    if (!frame) throw new Error("Missing Board");
    const swipeStart = frame.x + frame.width * 0.78;
    // Stay clear of the move button, which intentionally blocks native scroll.
    expect(
      await first.evaluate(
        (element, point) => {
          const hit = document.elementFromPoint(point.x, point.y);
          return hit && element.contains(hit) && !hit.closest("button");
        },
        { x: swipeStart, y }
      )
    ).toBe(true);
    await touch("touchStart", { x: swipeStart, y });
    // Space touch moves over animation frames so a near-instant synthetic
    // gesture cannot fling straight past the next column on a busy runner.
    for (let step = 1; step <= 8; step++) {
      await page.evaluate(
        () =>
          new Promise<void>((resolve) =>
            requestAnimationFrame(() => requestAnimationFrame(() => resolve()))
          )
      );
      await touch("touchMove", { x: swipeStart - frame.width * (step / 12), y });
    }
    await touch("touchEnd");
    await expect(scroller).toHaveAttribute("data-swipe-ended", "");
    await expectSnap(progress);
    await expect(card).toBeInViewport({ ratio: 0.9 });
    await expect(preview).toHaveCount(0);

    await holdCard();
    await touch("touchEnd");
    await expect(preview).toHaveCount(0);
    expect(writes).toEqual([]);

    await dragToDone((await holdCard()).y);
    await touch("touchCancel");
    await expect(preview).toHaveCount(0);
    expect(writes).toEqual([]);

    await page.getByRole("button", { name: "Previous column" }).tap();
    await expect(card).toBeInViewport({ ratio: 0.9 });
    await dragToDone((await holdCard()).y);
    expect(writes).toEqual([]);
    await touch("touchMove", await hit(done.getByRole("heading")));
    await touch("touchEnd");
    await expect(done.getByText(task.title, { exact: true })).toBeInViewport();
    expect(writes).toEqual([
      {
        ...scope,
        view: board.id,
        revision: view.revision,
        taskRevision: task.revision,
        status: "done",
        previousId: null,
        nextId: null,
      },
    ]);

    const previous = page.getByRole("button", { name: "Previous column" });
    await previous.tap();
    await expectSnap(progress);
    await previous.tap();
    await expectSnap(todo);
    const peer = todo.getByText("Task 2", { exact: true });
    await expect(peer).toBeInViewport({ ratio: 0.9 });
    const start = await hit(peer);
    const scrollTop = await page.evaluate(() => window.scrollY);
    await touch("touchStart", start);
    for (const dy of [35, 80, 125]) await touch("touchMove", { x: start.x, y: start.y - dy });
    await touch("touchEnd");
    await expect.poll(() => page.evaluate(() => window.scrollY)).toBeGreaterThan(scrollTop + 30);
    expect(writes).toHaveLength(1);
  });
});

test("Android moves a saved Board card once and waits for canonical lanes before reordering", async ({
  page,
}) => {
  const first: typeof task = {
    ...task,
    id: "01994860-38b2-7123-8316-78234be12237",
    title: "Pack",
    status: "todo",
  };
  const last = { ...first, id: "01994860-38b2-7123-8316-78234be12238", title: "Print tickets" };
  const moved = { ...task, status: "todo", revision: "9007199254740994" };
  const view = { ...board, revision: "9007199254740995" };
  const latest = { ...board, revision: "9007199254740996" };
  const requests: object[] = [];
  const save = Promise.withResolvers<typeof latest>();
  const reload = Promise.withResolvers<void>();
  let reads = 0;
  const grip = await openBoard(
    page,
    async () => {
      if (++reads === 1) return { view, items: [first, last, task], limits: [] };
      await reload.promise;
      return {
        view: latest,
        items: [first, last, moved],
        limits: [
          { lane: { kind: "status", status: "todo" }, count: 3, maxItems: 2, warning: true },
        ],
      };
    },
    (input) => {
      requests.push(input);
      return requests.length === 1 ? save.promise : { code: "CONFLICT" };
    }
  );
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  await grip.click();
  await page.getByRole("combobox", { name: `Move ${task.title} to status` }).selectOption("Todo");
  await expect(grip).toBeDisabled();
  await signal(page, { cursor: "7" });
  await grip.press("ArrowLeft");
  expect(reads).toBe(1);
  const target = { ...scope, view: board.id };
  expect(requests).toEqual([
    {
      ...target,
      revision: view.revision,
      taskRevision: task.revision,
      status: "todo",
      previousId: last.id,
      nextId: null,
    },
  ]);
  save.resolve(latest);
  await expect.poll(() => reads).toBe(2);
  await expect(grip).toBeDisabled();
  reload.resolve();
  await expect(page.getByRole("region", { name: "Todo" }).getByText(task.title)).toBeVisible();
  await expect(page.getByText("Over the work-in-progress limit of 2.")).toBeVisible();
  await expect(grip).toBeEnabled();
  await grip.press("ArrowUp");
  await expect(page.getByRole("alert")).toContainText("Board changed");
  await expect(grip).toBeEnabled();
  expect(requests).toHaveLength(2);
  expect(requests[1]).toEqual({
    ...target,
    revision: latest.revision,
    taskRevision: moved.revision,
    previousId: first.id,
    nextId: last.id,
  });
  expect(reads).toBe(3);
});

test("Android rejects mismatched and partial Boards and never replays an uncertain move", async ({
  page,
}) => {
  const view = { ...board, revision: "4" };
  const good = { view, items: [task], limits: [] };
  const responses = [
    good,
    { ...good, view: { ...view, projectId: task.id } },
    { ...good, items: [task, task] },
    { code: "LARGE" },
  ];
  const moves: object[] = [];
  const grip = await openBoard(
    page,
    () => responses.shift(),
    (input) => {
      moves.push(input);
      return { ...view, id: task.id, revision: "5" };
    }
  );
  await grip.press("ArrowRight");
  await expect(page.getByText("Couldn’t confirm the move.", { exact: false })).toBeVisible();
  await expect(page.getByText("Couldn’t load this page.", { exact: false })).toBeVisible();
  await expect(grip).toHaveCount(0);
  const refresh = page.getByRole("button", { name: "Refresh" });
  await refresh.click();
  await expect.poll(() => responses.length).toBe(1);
  await expect(page.getByRole("alert")).toContainText("Couldn’t load this page");
  await refresh.click();
  await expect(page.getByRole("alert")).toContainText("more than 100 tasks");
  await page.getByRole("link", { name: "Tasks", exact: true }).click();
  await expect(page.getByRole("heading", { name: task.title })).toBeVisible();
  expect(moves).toHaveLength(1);
});

for (const outcome of ["CONFLICT", "UNAVAILABLE", "saved"]) {
  test(`Android keeps a pending Board move through foreground verification (${outcome})`, async ({
    page,
  }) => {
    const view = { ...board, revision: "4" };
    const pending = Promise.withResolvers<object>();
    const verified = Promise.withResolvers<typeof account>();
    let checks = 0;
    let reads = 0;
    let writes = 0;
    const grip = await openBoard(
      page,
      () => {
        reads++;
        return { view, items: [task], limits: [] };
      },
      () => {
        writes++;
        return pending.promise;
      },
      () => (++checks === 1 ? account : verified.promise)
    );
    await grip.press("ArrowRight");
    await expect.poll(() => writes).toBe(1);
    await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
    await expect(
      page.getByRole("status").filter({ hasText: "Checking your session" })
    ).toBeVisible();
    await expect(page.getByText(board.title)).toHaveCount(0);
    await expect(grip).toHaveCount(0);
    pending.resolve(outcome === "saved" ? { ...view, revision: "5" } : { code: outcome });
    verified.resolve(account);
    const alert = page.getByRole("alert");
    if (outcome === "saved") {
      // The response acknowledged revision 5, so a stale revision 4 cannot enable another move.
      await expect(alert).toContainText("Couldn’t load this page");
      await expect(grip).toHaveCount(0);
    } else {
      await expect(alert).toContainText(
        outcome === "CONFLICT" ? "Board changed" : "Couldn’t confirm the move"
      );
      await expect(grip).toBeEnabled();
    }
    expect(reads).toBe(2);
    expect(writes).toBe(1);
  });
}

const roadmap = {
  id: "01994860-38b2-7123-8316-78234be12239",
  projectId: project.id,
  title: "Trip Roadmap",
};
const timeline = {
  ...roadmap,
  revision: "9007199254740997",
  roadmapStartFieldId: null,
  roadmapEndFieldId: "01994860-38b2-7123-8316-78234be12240",
};
const scheduled = { ...task, start: "2026-12-14", end: "2026-12-19" };
const dateScope = { ...scope, view: timeline.id, revision: timeline.revision };

async function openRoadmap(
  page: Page,
  read: () => unknown,
  save: (input: Record<string, string>) => unknown,
  restore: () => unknown = () => account
) {
  const args = { origin, owner, project: project.id };
  await bridge(page, (name, input) => {
    switch (name) {
      case "plugin:reader|restore":
        return restore();
      case "plugin:reader|projects":
        return { items: [project], total: 1 };
      case "plugin:reader|tasks":
        return { items: [task], total: 1 };
      case "plugin:reader|views":
        expect(input).toEqual(args);
        return savedView(roadmap, "roadmap");
      case "plugin:reader|roadmap":
        expect(input).toEqual({ ...args, view: roadmap.id });
        return read();
      case "plugin:reader|dates":
        return save(input);
      default:
        throw new Error(name);
    }
  });
  await page.goto("/");
  await page.getByRole("link", { name: /Lisbon/ }).click();
  await page.getByRole("link", { name: roadmap.title }).click();
  return page.getByRole("button", { name: task.title, exact: true });
}

test.describe("Android Roadmap touch", () => {
  test.use({ hasTouch: true, isMobile: true });
  test("pans and pinches the timeline without turning a two-finger gesture into a date edit", async ({
    page,
    context,
  }) => {
    await page.clock.setFixedTime(new Date("2026-12-14T12:00:00Z"));
    const writes: object[] = [];
    await openRoadmap(
      page,
      () => ({ view: timeline, items: [scheduled] }),
      (args) => {
        writes.push(args);
        return { code: "CONFLICT" };
      },
      () => ({ ...account, expires: Date.parse("2027-01-01T00:00:00Z") })
    );
    const week = page.getByRole("button", { name: "Week", exact: true });
    const month = page.getByRole("button", { name: "Month", exact: true });
    const bar = page.getByRole("button", { name: /^Open Book the train/ });
    const dialog = page.getByRole("dialog", { name: "Roadmap Dates" });
    const scroll = page.locator(".timeline-scroll");
    const session = await context.newCDPSession(page);
    async function touch(
      type: "touchStart" | "touchMove" | "touchEnd" | "touchCancel",
      ...points: { x: number; y: number }[]
    ) {
      await session.send("Input.dispatchTouchEvent", {
        type,
        touchPoints: points.map((point, id) => ({ ...point, id })),
      });
    }

    await expect(week).toHaveAttribute("aria-pressed", "true");
    const header = await center(page.locator(".timeline-caption"));
    await touch("touchStart", { x: 290, y: header.y });
    await touch("touchMove", { x: 250, y: header.y });
    await touch("touchMove", { x: 140, y: header.y });
    await touch("touchEnd");
    await expect.poll(() => scroll.evaluate((el) => el.scrollLeft)).toBeGreaterThan(20);

    await scroll.evaluate((el) => {
      el.scrollLeft = el.scrollWidth;
    });
    await expect(bar).toBeInViewport();
    const first = await center(bar);
    const moved = { x: first.x + 14, y: first.y };
    const second = { x: moved.x + 80, y: first.y };
    await touch("touchStart", first);
    await touch("touchMove", moved);
    await expect(page.locator(".timeline-bar")).toHaveAttribute("data-moving", "true");
    await touch("touchStart", moved, second);
    await expect(page.locator(".timeline-bar")).toHaveAttribute("data-moving", "false");
    await touch("touchMove", { x: moved.x + 28, y: first.y }, { x: second.x - 24, y: first.y });
    await touch("touchEnd");
    await expect(month).toHaveAttribute("aria-pressed", "true");
    await expect(dialog).toHaveCount(0);

    const left = { x: 145, y: header.y };
    const right = { x: 225, y: header.y };
    const spread = [
      { x: 95, y: header.y },
      { x: 275, y: header.y },
    ];
    await touch("touchStart", left, right);
    await touch("touchMove", ...spread);
    await touch("touchCancel");
    await expect(month).toHaveAttribute("aria-pressed", "true");
    await touch("touchStart", left, right);
    await touch("touchMove", ...spread);
    await touch("touchEnd");
    await expect(week).toHaveAttribute("aria-pressed", "true");
    await expect(bar).toHaveAccessibleName(/14 Dec to 19 Dec/);
    expect(writes).toEqual([]);

    await bar.tap();
    await expect(dialog).toBeVisible();
    await expect(dialog.getByLabel("Start")).toHaveValue(scheduled.start);
    await expect(dialog.getByLabel("Due")).toHaveValue(scheduled.end);

    await dialog.getByRole("button", { name: "Cancel" }).tap();
    const later = page.getByRole("button", { name: "Later dates" });
    const firstDate = page.locator(".timeline-dates span").first();
    await page.getByRole("button", { name: "Today", exact: true }).tap();
    await later.tap();
    await later.tap();
    await expect(firstDate).toHaveText("14 Dec");
    const focus = await page
      .locator(".timeline-dates")
      .evaluate((element) => (185 - element.getBoundingClientRect().left) / element.clientWidth);
    const date = new Date(Date.UTC(2026, 11, 14 + Math.round(focus * 36)));
    await touch("touchStart", left, right);
    await touch("touchMove", ...spread);
    await touch("touchEnd");
    await expect(page.getByRole("button", { name: "Day", exact: true })).toHaveAttribute(
      "aria-pressed",
      "true"
    );
    await expect(firstDate).toHaveText(
      new Intl.DateTimeFormat("en-GB", { day: "numeric", month: "short", timeZone: "UTC" }).format(
        date
      )
    );
    expect(writes).toEqual([]);
  });

  test("moves, resizes and clears effective dates with exact, independent revisions", async ({
    page,
    context,
  }) => {
    await page.clock.setFixedTime(new Date("2026-12-14T12:00:00Z"));
    let current: typeof task & { start: string | null } = scheduled;
    const writes: object[] = [];
    const row = await openRoadmap(
      page,
      () => ({ view: timeline, items: [current] }),
      (args) => {
        writes.push(args);
        const { start, end } = args;
        const taskRevision = String(BigInt(current.revision) + 1n);
        current = { ...current, start, end, revision: taskRevision };
        return { taskRevision, start, end };
      },
      () => ({ ...account, expires: Date.parse("2027-01-01T00:00:00Z") })
    );
    await expect(row).toBeVisible();
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(
      true
    );
    await page.getByRole("button", { name: "Day", exact: true }).tap();
    const week = page.getByRole("button", { name: "Week", exact: true });
    await expect(week).toHaveAttribute("aria-pressed", "false");
    await week.tap();
    await expect(week).toHaveAttribute("aria-pressed", "true");
    const scroll = page.locator(".timeline-scroll");
    expect(
      await scroll.evaluate((el) => {
        el.scrollLeft = el.scrollWidth;
        return el.scrollLeft;
      })
    ).toBeGreaterThan(0);
    const session = await context.newCDPSession(page);
    const day = await page
      .locator(".timeline-track")
      .evaluate((el) => el.getBoundingClientRect().width / 42);
    async function swipe(control: Locator, days: number) {
      await expect(control).toBeEnabled();
      await expect(control).toBeInViewport();
      const { x, y } = await center(control);
      await session.send("Input.dispatchTouchEvent", {
        type: "touchStart",
        touchPoints: [{ x, y }],
      });
      await session.send("Input.dispatchTouchEvent", {
        type: "touchMove",
        touchPoints: [{ x: x + days * day, y }],
      });
      await session.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    }
    const bar = page.getByRole("button", { name: /^Open Book the train/ });
    await swipe(bar, 2);
    await expect(bar).toHaveAccessibleName(/16 Dec to 21 Dec/);
    await swipe(page.getByRole("button", { name: "Change start date for Book the train" }), 1);
    await expect(bar).toHaveAccessibleName(/17 Dec to 21 Dec/);
    await bar.tap();
    const dialog = page.getByRole("dialog", { name: "Roadmap Dates" });
    const start = dialog.getByLabel("Start");
    const due = dialog.getByLabel("Due");
    await expect(start).toHaveValue("2026-12-17");
    await expect(due).toHaveValue("2026-12-21");
    await due.fill("2026-12-16");
    const save = dialog.getByRole("button", { name: "Save Dates" });
    await expect(save).toBeDisabled();
    await start.fill("");
    await due.fill("");
    await save.tap();
    await expect(page.getByRole("button", { name: "Schedule Book the train" })).toBeVisible();
    expect(writes).toEqual([
      { ...dateScope, taskRevision: task.revision, start: "2026-12-16", end: "2026-12-21" },
      { ...dateScope, taskRevision: "9007199254740994", start: "2026-12-17", end: "2026-12-21" },
      { ...dateScope, taskRevision: "9007199254740995", start: null, end: null },
    ]);
  });
});

test("Android retains a pending date acknowledgement through foreground verification and refuses stale reloads", async ({
  page,
}) => {
  const saved = { taskRevision: "9007199254740994", start: null, end: "2027-01-10" };
  const current = { ...task, start: null, end: null };
  const latest = { ...current, revision: saved.taskRevision, end: saved.end };
  const responses = [current, current, { ...latest, end: null }, latest];
  const pending = Promise.withResolvers<typeof saved>();
  const verified = Promise.withResolvers<typeof account>();
  const writes: object[] = [];
  let verification = Promise.resolve(account);
  const row = await openRoadmap(
    page,
    () => ({ view: timeline, items: [responses.shift()] }),
    (input) => {
      writes.push(input);
      return pending.promise;
    },
    () => verification
  );
  const schedule = page.getByRole("button", { name: "Schedule Book the train" });
  await schedule.click();
  await page.getByLabel("Due", { exact: true }).fill(saved.end);
  await page.getByRole("button", { name: "Save Dates" }).click();
  await expect.poll(() => writes.length).toBe(1);
  await signal(page, { cursor: "22" });
  // Hold the check during this edit. The browser may verify the session while opening the Roadmap.
  verification = verified.promise;
  await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
  await expect(page.getByRole("status").filter({ hasText: "Checking your session" })).toBeVisible();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(page.getByText(roadmap.title)).toHaveCount(0);
  expect(responses).toHaveLength(3);
  pending.resolve(saved);
  verified.resolve(account);
  const alert = page.getByRole("alert");
  await expect(alert).toContainText("Couldn’t load this page");
  await expect(schedule).toHaveCount(0);
  const refresh = page.getByRole("button", { name: "Refresh" });
  await refresh.click();
  await expect.poll(() => responses.length).toBe(1);
  await expect(alert).toContainText("Couldn’t load this page");
  await refresh.click();
  await row.click();
  await expect(page.getByLabel("Due", { exact: true })).toHaveValue(saved.end);
  expect(writes).toEqual([
    { ...dateScope, taskRevision: task.revision, start: null, end: saved.end },
  ]);
});

test("Android keeps date drafts through changes and requires review of conflicts and uncertain writes", async ({
  page,
}) => {
  const row = { ...scheduled, end: null };
  const moved = { ...row, revision: "9007199254740994", start: "2026-12-16" };
  const responses = [row, moved, moved, moved];
  const writes: object[] = [];
  const reload = Promise.withResolvers<void>();
  const name = await openRoadmap(
    page,
    async () => {
      if (responses.length === 2) await reload.promise;
      return { view: timeline, items: [responses.shift()] };
    },
    (args) => {
      writes.push(args);
      return writes.length === 1
        ? { code: "CONFLICT" }
        : { taskRevision: "9007199254740995", start: null, end: null };
    }
  );
  await name.click();
  const dialog = page.getByRole("dialog");
  const input = dialog.getByLabel("Start");
  await input.fill("2026-12-24");
  await signal(page, { cursor: "25" });
  await expect(dialog.getByRole("status")).toContainText(moved.start);
  await expect(input).toHaveValue("2026-12-24");
  const save = dialog.getByRole("button", { name: "Save Draft" });
  await save.click();
  await expect(dialog.getByRole("alert")).toContainText("Roadmap changed");
  await expect(save).toBeDisabled();
  expect(writes).toHaveLength(1);
  reload.resolve();
  await expect(save).toBeEnabled();
  await save.click();
  await expect(dialog.getByRole("alert")).toContainText("Couldn’t confirm the save");
  await expect(input).toBeEnabled();
  await expect(input).toHaveValue("2026-12-24");
  await dialog.getByRole("button", { name: "Cancel" }).click();
  const write = { ...dateScope, taskRevision: moved.revision, start: "2026-12-24", end: null };
  expect(writes).toEqual([write, write]);
});

test("Android protects a single-field draft when the owner or source changes", async ({ page }) => {
  const view = { ...timeline, roadmapStartFieldId: timeline.roadmapEndFieldId };
  let checks = 0;
  const writes: object[] = [];
  let source = view.roadmapStartFieldId;
  await openRoadmap(
    page,
    () => ({
      view: { ...view, roadmapStartFieldId: source },
      items: [{ ...task, start: null, end: null }],
    }),
    (args) => writes.push(args),
    () => (++checks === 1 ? account : { ...account, owner: task.id })
  );
  await page.getByRole("button", { name: "Schedule Book the train" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Due").fill("2026-12-25");
  await expect(dialog.getByLabel("Start")).toHaveValue("2026-12-25");
  source = board.id;
  await signal(page, { cursor: "39" });
  await expect(dialog.getByRole("status")).toContainText("no longer available");
  await expect(dialog.getByRole("button", { name: "Save Draft" })).toBeDisabled();
  await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
  await expect(page.getByRole("heading", { name: "Projects", exact: true })).toBeVisible();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByText(roadmap.title)).toHaveCount(0);
  expect(writes).toEqual([]);
});

test("Android rejects mismatched, duplicate and oversized Roadmaps and offers Tasks", async ({
  page,
}) => {
  const responses = [
    { view: { ...timeline, projectId: task.id }, items: [scheduled] },
    { view: timeline, items: [scheduled, scheduled] },
    { code: "LARGE" },
  ];
  const row = await openRoadmap(
    page,
    () => responses.shift(),
    () => {
      throw new Error("Unexpected date write");
    }
  );
  const alert = page.getByRole("alert");
  const refresh = page.getByRole("button", { name: "Refresh" });
  await expect(alert).toContainText("Couldn’t load this page");
  await refresh.click();
  await expect.poll(() => responses.length).toBe(1);
  await expect(alert).toContainText("Couldn’t load this page");
  await refresh.click();
  await expect(alert).toContainText("more than 100 tasks");
  await expect(row).toHaveCount(0);
  await page.getByRole("link", { name: "Tasks", exact: true }).click();
  await expect(page.getByRole("heading", { name: task.title })).toBeVisible();
});

test("Android compares an earlier date acknowledgement only against its original sources", async ({
  page,
}) => {
  const saved = { taskRevision: "9007199254740994", start: null, end: "2027-01-10" };
  const current = { ...task, start: null, end: null };
  const latest = { ...current, revision: saved.taskRevision, end: saved.end };
  const newView = { ...timeline, revision: "9007199254740998", roadmapEndFieldId: null };
  const changed = { ...latest, end: task.end };
  const responses = [
    { view: timeline, items: [current] },
    { view: timeline, items: [latest] },
    { view: newView, items: [changed] },
    { view: newView, items: [changed] },
  ];
  const writes: object[] = [];
  const row = await openRoadmap(
    page,
    () => responses.shift(),
    (args) => {
      writes.push(args);
      return writes.length === 1 ? saved : { code: "UNAVAILABLE" };
    }
  );
  const dialog = page.getByRole("dialog");
  const due = dialog.getByLabel("Due");
  const save = dialog.getByRole("button", { name: "Save Dates" });
  await page.getByRole("button", { name: "Schedule Book the train" }).click();
  await due.fill(saved.end);
  await save.click();
  await expect(row).toBeEnabled();
  await page.getByRole("button", { name: "Refresh" }).click();
  await row.click();
  await expect(due).toHaveValue("2030-10-10");
  await due.fill("");
  await save.click();
  await expect(dialog.getByRole("alert")).toContainText("Couldn’t confirm the save");
  await expect(dialog.getByRole("status")).toContainText("2030-10-10");
  await expect(dialog.getByRole("button", { name: "Save Draft" })).toBeEnabled();
  expect(writes).toEqual([
    { ...dateScope, taskRevision: task.revision, start: null, end: saved.end },
    {
      ...dateScope,
      revision: newView.revision,
      taskRevision: saved.taskRevision,
      start: null,
      end: null,
    },
  ]);
});

test("Android freezes visible projects and tasks and verifies before resuming a new task", async ({
  page,
  context,
}) => {
  const check = Promise.withResolvers<typeof account>();
  const reload = Promise.withResolvers<void>();
  let restores = 0;
  let reads = 0;
  let directoryRead = false;
  const writes: object[] = [];
  await bridge(page, async (name, args) => {
    switch (name) {
      case "plugin:reader|restore":
        return ++restores === 3 ? check.promise : account;
      case "plugin:reader|projects":
        directoryRead = true;
        return { items: [project], total: 1 };
      case "plugin:reader|tasks":
        expect(args).toEqual({ origin, owner, project: project.id, offset: 0 });
        if (++reads === 3) await reload.promise;
        return { items: [task], total: 1 };
      case "plugin:reader|create":
        writes.push(args);
        return { ...task, status: "todo", title: args.title, end: null };
      default:
        throw new Error(name);
    }
  });
  await page.goto("/");
  await expect.poll(() => directoryRead, { timeout: 15000 }).toBe(true);
  const card = page.getByRole("link", { name: /Lisbon/ });
  await expect(card).toBeVisible();
  await context.setOffline(true);
  await expect(card).toBeVisible();
  await expect(page.getByRole("status").filter({ hasText: "Offline" })).toBeVisible();
  await expect(page.getByRole("button", { name: "New", exact: true })).toBeDisabled();
  await expect(page.getByRole("button", { name: "Search", exact: true })).toBeDisabled();
  await expect(page.getByRole("button", { name: "Refresh" })).toBeDisabled();
  await context.setOffline(false);
  await card.click();
  const add = page.getByRole("button", { name: "New Task" });
  await expect(add).toBeEnabled();
  await context.setOffline(true);
  await expect(page.getByRole("heading", { name: task.title })).toBeVisible();
  await expect(page.getByRole("button", { name: /Edit Task Details/ })).toBeDisabled();
  await expect(add).toBeDisabled();
  await context.setOffline(false);
  await expect(page.getByRole("status").filter({ hasText: "Checking" })).toBeVisible();
  await expect(page.getByText(task.title)).toHaveCount(0);
  expect(reads).toBe(1);
  check.resolve(account);
  await add.click();
  const input = page.getByLabel("Task Name");
  await input.fill("Find train tickets");
  await context.setOffline(true);
  await expect(input).toBeDisabled();
  const submit = page.getByRole("button", { name: "Create Task" });
  await expect(submit).toBeDisabled();
  await page.locator("dialog form").evaluate((form: HTMLFormElement) => form.requestSubmit());
  await context.setOffline(false);
  await expect.poll(() => reads).toBe(3);
  await expect(submit).toBeDisabled();
  await expect(input).toHaveValue("Find train tickets");
  reload.resolve();
  await expect(submit).toBeEnabled();
  expect(writes).toEqual([]);
  await submit.click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  expect(writes).toEqual([{ origin, owner, project: project.id, title: "Find train tickets" }]);
});

test("Android suspends Board moves and the channel until verification and canonical reload", async ({
  page,
  context,
}) => {
  const check = Promise.withResolvers<typeof account>();
  const reload = Promise.withResolvers<void>();
  let restores = 0;
  let reads = 0;
  let moves = 0;
  const grip = await openBoard(
    page,
    async () => {
      if (++reads === 2) await reload.promise;
      return { view: { ...board, revision: "4" }, items: [task], limits: [] };
    },
    () => moves++,
    () => (++restores === 1 ? account : check.promise)
  );
  await expect(grip).toBeEnabled();
  await context.setOffline(true);
  await expect(grip).toBeDisabled();
  await expect(page.getByText(task.title, { exact: true })).toBeVisible();
  await expect.poll(async () => (await stream(page)).generation).toBeUndefined();
  await context.setOffline(false);
  await expect(page.getByRole("status").filter({ hasText: "Checking" })).toBeVisible();
  await expect(grip).toHaveCount(0);
  expect(reads).toBe(1);
  expect((await stream(page)).watches).toBe(1);
  check.resolve(account);
  await expect.poll(() => reads).toBe(2);
  await expect(grip).toHaveCount(0);
  reload.resolve();
  await expect(grip).toBeEnabled();
  expect(moves).toBe(0);
});

test("Android keeps offline Roadmap dates for review and hides them after background or denial", async ({
  page,
  context,
}) => {
  let restores = 0;
  let saves = 0;
  let current = scheduled;
  const name = await openRoadmap(
    page,
    () => ({ view: timeline, items: [current] }),
    () => saves++,
    () => (++restores > 2 ? { code: "DENIED" } : account)
  );
  await name.click();
  const dialog = page.getByRole("dialog");
  const input = dialog.getByLabel("Start");
  await input.fill("2026-12-13");
  await context.setOffline(true);
  await expect(input).toBeDisabled();
  await expect(dialog.getByRole("button", { name: "Save Dates" })).toBeDisabled();
  current = { ...scheduled, revision: "9007199254740994", start: "2026-12-15" };
  await context.setOffline(false);
  await expect(dialog.getByRole("status")).toContainText(current.start);
  await expect(input).toHaveValue("2026-12-13");
  await expect(dialog.getByRole("button", { name: "Save Draft" })).toBeEnabled();
  await context.setOffline(true);
  await expect(input).toBeDisabled();
  await page.evaluate(() =>
    window.dispatchEvent(new PageTransitionEvent("pagehide", { persisted: true }))
  );
  await expect(dialog).toHaveCount(0);
  await page.evaluate(() =>
    window.dispatchEvent(new PageTransitionEvent("pageshow", { persisted: true }))
  );
  await expect(page.getByRole("alert")).toBeVisible();
  await expect(page.getByText(account.displayName)).toHaveCount(0);
  await context.setOffline(false);
  await expect(page.getByRole("alert")).toContainText("Your session ended");
  await expect(dialog).toHaveCount(0);
  expect(saves).toBe(0);
});

test("Android never opens a private page on a cold offline launch", async ({ page }) => {
  const calls: string[] = [];
  await page.addInitScript(() => Object.defineProperty(navigator, "onLine", { value: false }));
  await bridge(page, (name) => {
    calls.push(name);
    return name === "plugin:reader|restore" ? account : { items: [project], total: 1 };
  });
  await page.goto("/");
  await expect(page.getByRole("alert")).toBeVisible();
  await expect(page.getByText(account.displayName)).toHaveCount(0);
  await expect(page.getByText(project.title)).toHaveCount(0);
  expect(calls).toEqual([]);
});

test("Android keeps only the matching offline page during a pending live refresh", async ({
  page,
  context,
}) => {
  let reads = 0;
  const refresh = Promise.withResolvers<void>();
  const tasks = Promise.withResolvers<void>();
  await bridge(page, async (name) => {
    if (name === "plugin:reader|restore") return account;
    if (name === "plugin:reader|tasks") {
      await tasks.promise;
      return { items: [task], total: 1 };
    }
    if (name !== "plugin:reader|projects") throw new Error(name);
    if (++reads === 2) await refresh.promise;
    return { items: [project], total: 1 };
  });
  await page.goto("/");
  const card = page.getByRole("link", { name: /Lisbon/ });
  const add = page.getByRole("button", { name: "New", exact: true });
  await expect(card).toBeVisible();
  await signal(page, { cursor: "1" });
  await expect.poll(() => reads).toBe(2);
  await context.setOffline(true);
  await expect(card).toBeVisible();
  await expect(add).toBeDisabled();
  refresh.resolve();
  await context.setOffline(false);
  await expect(add).toBeEnabled();
  await card.click();
  await context.setOffline(true);
  await expect(page.getByText("Offline. Changes are unavailable.")).toBeVisible();
  await expect(page.getByText("Reconnect to load this page.")).toBeVisible();
  await expect(card).toHaveCount(0);
  tasks.resolve();
  await context.setOffline(false);
  await expect(page.getByRole("heading", { name: task.title })).toBeVisible();
});

test("Android drops a visible Board when an interrupted read reports session denial", async ({
  page,
  context,
}) => {
  const refresh = Promise.withResolvers<{ code: string }>();
  let reads = 0;
  const grip = await openBoard(
    page,
    () =>
      ++reads === 1
        ? { view: { ...board, revision: "4" }, items: [task], limits: [] }
        : refresh.promise,
    () => {
      throw new Error("unexpected move");
    }
  );
  await expect(grip).toBeEnabled();
  await signal(page, { cursor: "1" });
  await expect.poll(() => reads).toBe(2);
  await context.setOffline(true);
  await expect(page.getByText("Offline. Changes are unavailable.")).toBeVisible();
  await expect(grip).toBeDisabled();
  refresh.resolve({ code: "DENIED" });
  await expect(page.getByRole("alert")).toBeVisible();
  await expect(page.getByText(account.displayName)).toHaveCount(0);
  await expect(grip).toHaveCount(0);
});

test.describe("Android backups", () => {
  test.use({ hasTouch: true, isMobile: true });
  const scope = { origin, owner };
  const unlocked = { ...account, encryption: privateVault };
  const handle = "7a45fb3e-31ae-47bc-959c-4cbcbf357233";
  const preview = {
    version: 1,
    createdAt: "2026-02-01T00:00:00Z",
    projects: 2,
    goals: 1,
    tasks: 31,
    subtasks: 4,
    attachments: 7,
  };
  const pick = "Choose and Preview Backup";

  async function open(
    page: Page,
    mode: "Download" | "Import",
    respond: (command: string, args: Record<string, string>) => unknown,
    restore: () => unknown = () => unlocked
  ) {
    await bridge(page, (name, args) => {
      switch (name) {
        case "plugin:reader|restore":
          return restore();
        case "plugin:reader|projects":
          expect(args.archived).toBeUndefined();
          return { items: [project], total: 1 };
        case "plugin:reader|problems":
          return [];
        case "plugin:reader|sync":
          return;
        default:
          return blank[name] ?? respond(name.replace("plugin:reader|backup_", ""), args);
      }
    });
    await page.goto("/");
    await accountMenu(page).tap();
    await page.getByRole("button", { name: "Settings", exact: true }).tap();
    await page.getByRole("button", { name: `${mode} Backup` }).tap();
  }

  test("saves the full account without attachments in a device-encrypted export", async ({
    page,
  }) => {
    const calls: unknown[] = [];
    await open(page, "Download", (name, args) => {
      calls.push([name, args]);
      return {};
    });
    await expect(page.getByLabel("Include Attachments")).toBeChecked();
    await page.getByLabel("Include Attachments").uncheck();
    await expect(page.getByLabel("Scope")).toHaveCount(0);
    await expect(page.getByRole("button", { name: "Open Existing Backup" })).toHaveCount(0);
    expect(calls).toEqual([]);
    await expect(page.getByLabel("Encrypt Download")).toBeChecked();
    await page.getByLabel("Backup Password").fill(password);
    await expect(page.getByText("Download Encrypted ZIP")).toBeDisabled();
    await page.getByLabel("Confirm Password").fill(password);
    await page.getByText("Download Encrypted ZIP").tap();
    await expect(page.getByText("Backup saved.")).toBeVisible();
    expect(calls).toEqual([
      [
        "save",
        {
          ...scope,
          selection: {
            includeAttachments: false,
          },
          password,
        },
      ],
    ]);
  });

  test("reports omissions after the Android document picker saves a partial backup", async ({
    page,
  }) => {
    const omission = `1 missing (attachment), first ID ${task.id}`;
    await open(page, "Download", (name, args) => {
      expect(name).toBe("save");
      expect(args).toEqual({ ...scope, selection: { includeAttachments: true } });
      return { omissions: [omission] };
    });
    const dialog = page.getByRole("dialog", { name: "Download Backup" });
    await dialog.getByLabel("Encrypt Download").uncheck();
    await dialog.getByRole("button", { name: "Download ZIP", exact: true }).tap();
    await expect(dialog.getByText("Backup saved.")).toBeVisible();
    const warning = dialog.getByRole("alert").filter({ hasText: "This backup is incomplete." });
    await expect(warning.getByRole("listitem")).toHaveText(omission);
  });

  for (const [reason, code, message] of [
    ["too many records", "BACKUP_ROW_LIMIT", "This backup includes more than 100,000 records."],
    [
      "too many attachments",
      "BACKUP_ATTACHMENT_LIMIT",
      "This backup includes more than 256 attachments. Export without attachments.",
    ],
    [
      "the archive processing limit",
      "BACKUP_FORMAT_LIMIT",
      "This backup exceeds the archive processing limits. Try exporting without attachments.",
    ],
    [
      "incomplete backup data",
      "BACKUP_INCOMPLETE",
      "Some records or attachments could not be included. No backup data was saved.",
    ],
    [
      "the device size limit",
      "BACKUP_TOO_LARGE",
      "This backup exceeds the 512 MiB limit. Try exporting without attachments.",
    ],
  ] as const) {
    test(`explains an export stopped by ${reason}`, async ({ page }) => {
      const calls: unknown[] = [];
      await open(page, "Download", (name, args) => {
        calls.push([name, args]);
        return { code, message: "Transfer failed" };
      });
      await page.getByLabel("Encrypt Download").uncheck();
      await page.getByRole("button", { name: "Download ZIP" }).tap();
      await expect(page.getByRole("alert").filter({ hasText: message })).toHaveText(message);
      await expect(page.getByText("Backup saved.")).toHaveCount(0);
      expect(calls).toEqual([["save", { ...scope, selection: { includeAttachments: true } }]]);
    });
  }

  test("rejects a malformed save result from the device", async ({ page }) => {
    const calls: unknown[] = [];
    await open(page, "Download", (name, args) => {
      calls.push([name, args]);
      return { id: project.id };
    });
    await page.getByLabel("Encrypt Download").uncheck();
    await page.getByRole("button", { name: "Download ZIP" }).tap();
    const error = page.getByRole("alert").filter({ hasText: "Couldn’t confirm the download" });
    await expect(error).toBeVisible();
    expect(calls).toEqual([["save", { ...scope, selection: { includeAttachments: true } }]]);
    await expect(page.getByText("Backup saved.")).toHaveCount(0);
  });

  test("writes a full unprotected backup through the verified native account", async ({ page }) => {
    const calls: unknown[] = [];
    await open(page, "Download", (name, args) => {
      calls.push([name, args]);
      return {};
    });
    await expect(page.getByLabel("Include Attachments")).toBeChecked();
    await page.getByLabel("Encrypt Download").uncheck();
    await expect(page.getByRole("alert")).toContainText("Anyone who gets this file");
    await page.getByRole("button", { name: "Download ZIP" }).tap();
    await expect(page.getByText("Backup saved.")).toBeVisible();
    expect(calls).toEqual([["save", { ...scope, selection: { includeAttachments: true } }]]);
  });

  test("waits for foreground verification and confirmation before merging the exact preview", async ({
    page,
  }) => {
    const calls: unknown[] = [];
    const picked = Promise.withResolvers<unknown>();
    const restored = Promise.withResolvers<unknown>();
    let checking = false;
    await open(
      page,
      "Import",
      (name, args) => {
        calls.push([name, args]);
        return name === "preview" ? picked.promise : preview;
      },
      () => (checking ? restored.promise : unlocked)
    );
    await page.getByLabel("Encrypted Backup").check();
    await expect(page.getByText(pick)).toBeDisabled();
    await page.getByLabel("Backup Password").fill(password);
    await page.getByText(pick).tap();
    await expect.poll(() => calls.length).toBe(1);
    checking = true;
    await page.evaluate(() => {
      Object.defineProperty(document, "hidden", { configurable: true, value: true });
      document.dispatchEvent(new Event("visibilitychange"));
    });
    picked.resolve({ handle, preview });
    await expect(page.getByRole("dialog")).toHaveCount(0);
    await page.evaluate(() => {
      Reflect.deleteProperty(document, "hidden");
      document.dispatchEvent(new Event("visibilitychange"));
    });
    await expect(page.getByText("Backup Preview")).toHaveCount(0);
    restored.resolve(unlocked);
    await expect(page.getByText("Backup Preview")).toBeVisible();
    await expect(page.getByRole("definition")).toHaveText(["2", "1", "31", "4", "7"]);
    await expect(page.getByText(/Merge into Casey Chen/)).toContainText(origin);
    expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
    expect(calls).toEqual([["preview", { ...scope, password }]]);
    await page.getByText("Merge Backup").tap();
    await expect(page.getByText("Backup merged.")).toBeVisible();
    expect(calls[1]).toEqual(["merge", { ...scope, handle, password }]);
    expect(calls).toHaveLength(2);
  });

  test("requires confirmation before transferring colliding record identities", async ({
    page,
  }) => {
    const calls: unknown[] = [];
    const transferToken = "a".repeat(64);
    await open(page, "Import", (name, args) => {
      calls.push([name, args]);
      return name === "preview" ? { handle, preview: { ...preview, transferToken } } : preview;
    });
    await page.getByText(pick).tap();
    await expect(page.getByRole("button", { name: "Merge Backup" })).toBeVisible();
    await page.getByLabel("Use new IDs only where another account already uses them").check();
    await expect(page.getByText(/External Taskies IDs stay unchanged/)).toBeVisible();
    expect(calls).toEqual([["preview", scope]]);
    await page.getByRole("button", { name: "Confirm Transfer" }).tap();
    await expect(page.getByText("Backup merged.")).toBeVisible();
    expect(calls).toEqual([
      ["preview", scope],
      ["merge", { ...scope, handle, transferToken }],
    ]);
  });

  test("discards a plain preview on cancel and never exposes a file path", async ({ page }) => {
    const calls: unknown[] = [];
    await open(page, "Import", (name, args) => {
      calls.push([name, args]);
      return name === "preview" ? { handle, preview } : {};
    });
    await page.getByText(pick).tap();
    await expect(page.getByText("Backup Preview")).toBeVisible();
    await page.getByRole("button", { name: "Cancel" }).tap();
    await expect
      .poll(() => calls)
      .toEqual([
        ["preview", scope],
        ["discard", { ...scope, handle }],
      ]);
    await expect(page.getByRole("dialog", { name: "Settings" })).toBeVisible();
  });

  test("rejects malformed counts, discards the file and recovers from a cancelled picker", async ({
    page,
  }) => {
    const calls: string[] = [];
    await open(page, "Import", (name) => {
      calls.push(name);
      if (calls.length === 1) return { code: "CANCELLED" };
      if (name === "preview") return { handle, preview: { ...preview, attachments: -1 } };
      return {};
    });
    await page.getByText(pick).tap();
    await expect(page.getByText(pick)).toBeVisible();
    await expect(page.getByRole("alert")).toHaveCount(0);
    await page.getByText(pick).tap();
    await expect(page.getByRole("alert")).toContainText("Couldn’t complete");
    expect(calls).toEqual(["preview", "preview", "discard"]);
    await expect(page.getByText("Merge Backup")).toHaveCount(0);
  });

  test("never retries a merge with an unconfirmed result", async ({ page }) => {
    const calls: string[] = [];
    await open(page, "Import", (name) => {
      calls.push(name);
      return name === "preview" ? { handle, preview } : { ...preview, tasks: 1 };
    });
    await page.getByText(pick).tap();
    await page.getByText("Merge Backup").tap();
    await expect(page.getByRole("alert")).toContainText("Couldn’t confirm the import");
    await expect(page.getByText("Merge Backup")).toHaveCount(0);
    expect(calls).toEqual(["preview", "merge"]);
  });

  test("honors a late session denial after the dialog closes", async ({ page }) => {
    const result = Promise.withResolvers<unknown>();
    let signedOut = false;
    await open(
      page,
      "Import",
      () => result.promise,
      () => (signedOut ? { origin } : unlocked)
    );
    await page.getByText(pick).tap();
    await page.getByText("Stop Waiting").tap();
    signedOut = true;
    result.resolve({ code: "DENIED" });
    await expect(accountMenu(page)).toHaveCount(0);
    await expect(page.getByRole("dialog")).toHaveCount(0);
    await expect(page.getByLabel("Username")).toBeVisible();
  });

  test("ignores a stale picker callback after signing out", async ({ page }) => {
    const result = Promise.withResolvers<unknown>();
    let restores = 0;
    await open(
      page,
      "Import",
      (name) => (name === "plugin:reader|logout" ? { origin } : result.promise),
      () => {
        restores++;
        return unlocked;
      }
    );
    await page.getByText(pick).tap();
    await page.getByText("Stop Waiting").tap();
    await page.getByRole("button", { name: "Cancel" }).tap();
    await accountMenu(page).tap();
    await page.getByRole("button", { name: "Sign Out" }).tap();
    const username = page.getByLabel("Username");
    await username.fill("next");
    const before = restores;
    result.resolve({ code: "STALE" });
    await username.press("End");
    await username.press("x");
    await expect(username).toHaveValue("nextx");
    expect(restores).toBe(before);
  });

  test("distinguishes an interrupted save from a successful download", async ({ page }) => {
    await open(page, "Download", () => ({ code: "UNAVAILABLE" }));
    await page.getByLabel("Encrypt Download").uncheck();
    await page.getByText("Download ZIP").tap();
    const error = page.getByRole("alert").filter({ hasText: "file may be incomplete" });
    await expect(error).toBeVisible();
    await expect(page.getByText("Backup saved.")).toHaveCount(0);
  });

  test("reports an invalid download as a save failure", async ({ page }) => {
    await open(page, "Download", () => ({ code: "INVALID_BACKUP" }));
    await page.getByLabel("Encrypt Download").uncheck();
    await page.getByText("Download ZIP").tap();
    const error = page.getByRole("alert").filter({ hasText: "The backup download was invalid" });
    await expect(error).toHaveText(
      "The backup download was invalid or incomplete. Try saving to a new file."
    );
    await expect(page.getByText("Backup saved.")).toHaveCount(0);
  });

  test("explains the attachment limit when the device cannot save the backup", async ({ page }) => {
    await open(page, "Download", () => ({ code: "BACKUP_ATTACHMENT_LIMIT" }));
    await page.getByLabel("Encrypt Download").uncheck();
    await page.getByText("Download ZIP").tap();
    const error = page.getByRole("alert").filter({ hasText: "more than 256 attachments" });
    await expect(error).toHaveText(
      "This backup includes more than 256 attachments. Export without attachments."
    );
    await expect(page.getByText("Backup saved.")).toHaveCount(0);
  });

  test("keeps encryption selected but clears passwords after the picker is cancelled", async ({
    page,
  }) => {
    const file = Promise.withResolvers<unknown>();
    await open(page, "Download", () => file.promise);
    await page.getByLabel("Encrypt Download").check();
    await page.getByLabel("Backup Password").fill(password);
    await page.getByLabel("Confirm Password").fill(password);
    await page.getByText("Download Encrypted ZIP").tap();
    await expect(page.getByText("Saving backup…")).toBeVisible();
    await page.evaluate(() => {
      Object.defineProperty(document, "hidden", { configurable: true, value: true });
      document.dispatchEvent(new Event("visibilitychange"));
    });
    await expect(page.getByRole("dialog")).toHaveCount(0);
    file.resolve({ code: "CANCELLED" });
    await page.evaluate(() => {
      Reflect.deleteProperty(document, "hidden");
      document.dispatchEvent(new Event("visibilitychange"));
    });
    await expect(page.getByLabel("Encrypt Download")).toBeChecked();
    await expect(page.getByLabel("Backup Password")).toHaveValue("");
    await expect(page.getByText("Download Encrypted ZIP")).toBeDisabled();
    await expect(page.getByText("Download ZIP", { exact: true })).toHaveCount(0);
  });
});

test("Android sends a confirmed assistant turn through fixed Reader commands", async ({ page }) => {
  const provider = {
    provider: "openai-compatible",
    model: "milestone-model",
    destination: "https://assistant.example.com/v1",
  };
  const sent: Record<string, string>[] = [];
  const saved: Record<string, string>[] = [];
  await bridge(page, (name, args) => {
    switch (name) {
      case "plugin:reader|restore":
        return account;
      case "plugin:reader|projects":
        return { items: [project], total: 1 };
      case "plugin:reader|ai_provider":
        return { data: provider };
      case "plugin:reader|ai_history":
        expect(args).toEqual({ origin, owner });
        return { data: saved };
      case "plugin:reader|ai_save_reply": {
        expect(args).toEqual({
          origin,
          owner,
          id: expect.any(String),
          prompt: "What comes first?",
          reply: "Plan one task.",
        });
        const { id, prompt, reply } = args;
        saved.push({ id, prompt, reply, createdAt: "2026-12-20T19:50:00Z" });
        return {};
      }
      case "plugin:reader|ai_clear_history":
        expect(args).toEqual({ origin, owner });
        saved.length = 0;
        return {};
      case "plugin:reader|ai_chat":
        sent.push(args);
        return {
          frames: 'event: text\ndata: {"text":"Plan one task."}\n\nevent: done\ndata: {}\n\n',
        };
      default:
        return blank[name] ?? {};
    }
  });
  await page.goto("/");
  await openAssistant(page);
  const dialog = page.getByRole("dialog", { name: "Ask AI" });
  await dialog.getByLabel("Prompt").fill("What comes first?");
  expect(sent).toEqual([]);
  await dialog.getByRole("button", { name: "Send Prompt" }).click();
  await expect(dialog.getByRole("region", { name: "Response" })).toHaveText("Plan one task.");
  expect(sent).toEqual([
    {
      origin,
      owner,
      id: expect.any(String),
      destination: provider.destination,
      model: provider.model,
      sendPrompt: true,
      prompt: "What comes first?",
    },
  ]);
  expect(saved).toHaveLength(0);
  await dialog.getByRole("button", { name: "Save Reply" }).click();
  await expect(dialog.locator("summary").getByText("What comes first?")).toBeVisible();
  await dialog.getByRole("button", { name: "Clear History", exact: true }).click();
  await dialog.getByRole("button", { name: "Confirm Clear History" }).click();
  await expect(dialog.getByText("No saved replies.")).toBeVisible();
});

test("Android shares only the selected project after explicit consent", async ({ page }) => {
  const provider = {
    provider: "openai-compatible",
    model: "milestone-model",
    destination: "https://assistant.example.com/v1",
  };
  const sent: Record<string, string>[] = [];
  await bridge(page, (name, args) => {
    switch (name) {
      case "plugin:reader|restore":
        return account;
      case "plugin:reader|projects":
        return { items: [project], total: 1 };
      case "plugin:reader|tasks":
        return { items: [task], total: 1 };
      case "plugin:reader|ai_provider":
        return { data: provider };
      case "plugin:reader|ai_chat":
        sent.push(args);
        return {
          frames:
            'event: text\ndata: {"text":"Lisbon has open tasks."}\n\nevent: done\ndata: {}\n\n',
        };
      default:
        return blank[name] ?? {};
    }
  });
  await page.goto("/");
  await page.getByRole("link", { name: /Lisbon/ }).click();
  await openAssistant(page);
  const dialog = page.getByRole("dialog", { name: "Ask AI" });
  await expect(dialog.getByText(/also shares Lisbon/)).toBeVisible();
  await dialog.getByLabel("Prompt").fill("Summarize the project.");
  expect(sent).toEqual([]);
  await dialog.getByRole("button", { name: "Send With Project" }).click();
  await expect(dialog.getByRole("region", { name: "Response" })).toHaveText(
    "Lisbon has open tasks."
  );
  expect(sent).toEqual([
    {
      origin,
      owner,
      id: expect.any(String),
      projectId: project.id,
      destination: provider.destination,
      model: provider.model,
      sendProjectData: true,
      sendPrompt: true,
      prompt: "Summarize the project.",
    },
  ]);
});

test("Android shares a real goal through its fixed command after explicit consent", async ({
  page,
}) => {
  const goal = {
    id: "01994860-38b2-7123-8316-78234be12236",
    title: "Travel",
    color: [15, 118, 110],
  };
  const provider = {
    provider: "openai-compatible",
    model: "milestone-model",
    destination: "https://assistant.example.com/v1",
  };
  const sent: { name: string; args: object }[] = [];
  await bridge(page, (name, args) => {
    switch (name) {
      case "plugin:reader|restore":
        return account;
      case "plugin:reader|goals":
        return { items: [goal], total: 1 };
      case "plugin:reader|projects":
        return { items: [], total: 0 };
      case "plugin:reader|ai_provider":
        return { data: provider };
      case "plugin:reader|ai_chat":
      case "plugin:reader|ai_goal_chat":
        sent.push({ name, args });
        return {
          frames: 'event: text\ndata: {"text":"Summary ready."}\n\nevent: done\ndata: {}\n\n',
        };
      default:
        return blank[name] ?? {};
    }
  });
  await page.goto("/");
  await page.getByRole("link", { name: "All Goals" }).click();
  await page.getByRole("link", { name: new RegExp(`^${goal.title}`) }).click();
  await openAssistant(page);
  const dialog = page.getByRole("dialog", { name: "Ask AI" });
  await expect(dialog.getByText(/also shares Travel’s title and counts/)).toBeVisible();
  const prompt = "Summarize the goal.";
  await dialog.getByLabel("Prompt").fill(prompt);
  expect(sent).toEqual([]);
  await dialog.getByRole("button", { name: "Send With Goal" }).click();
  await expect(dialog.getByRole("region", { name: "Response" })).toHaveText("Summary ready.");
  expect(sent).toEqual([
    {
      name: "plugin:reader|ai_goal_chat",
      args: {
        origin,
        owner,
        id: expect.any(String),
        destination: provider.destination,
        model: provider.model,
        sendPrompt: true,
        prompt,
        goalId: goal.id,
        sendGoalData: true,
      },
    },
  ]);
  await dialog.getByRole("button", { name: "Close Ask AI" }).click();
  await page.getByRole("link", { name: "Back" }).click();
  await openAssistant(page);
  await expect(dialog.getByRole("button", { name: "Send With Goal" })).toHaveCount(0);
});

test("Android assistant task draft saves only after review in Quick Add", async ({ page }) => {
  const writes: unknown[] = [];
  await bridge(page, (name, args) => {
    switch (name) {
      case "plugin:reader|restore":
        return account;
      case "plugin:reader|projects":
        return { items: [project], total: 1 };
      case "plugin:reader|tasks":
        return { items: [], total: 0 };
      case "plugin:reader|ai_provider":
        return {
          data: {
            provider: "openai",
            model: "test",
            destination: "https://assistant.example.com/v1",
          },
        };
      case "plugin:reader|ai_chat": {
        expect(args).not.toHaveProperty("projectId");
        const frame = JSON.stringify({ text: '{"title":"Pack rain gear"}' });
        return { frames: `event: text\ndata: ${frame}\n\nevent: done\ndata: {}\n\n` };
      }
      case "plugin:reader|create":
        writes.push(args);
        return { ...task, title: args.title, status: "todo", end: null };
      default:
        return blank[name] ?? {};
    }
  });
  await page.goto("/");
  await page.getByRole("link", { name: /Lisbon/ }).click();
  await openAssistant(page);
  const assistant = page.getByRole("dialog", { name: "Ask AI" });
  await assistant.getByLabel("Prompt").fill("Plan for the weather");
  await assistant.getByRole("button", { name: "Draft Task Title" }).click();
  await assistant.getByRole("button", { name: "Review Task" }).click();
  const editor = page.getByRole("dialog", { name: "New Task" });
  await expect(editor.getByLabel("Task Name")).toHaveValue("Pack rain gear");
  expect(writes).toEqual([]);
  await editor.getByLabel("Task Name").fill("Pack waterproof boots");
  await editor.getByRole("button", { name: "Create Task" }).click();
  await expect(editor).toHaveCount(0);
  expect(writes).toEqual([{ origin, owner, project: project.id, title: "Pack waterproof boots" }]);
});

test("Android shares a task through its fixed command after explicit consent", async ({ page }) => {
  const provider = {
    provider: "openai-compatible",
    model: "milestone-model",
    destination: "https://assistant.example.com/v1",
  };
  const sent: { name: string; args: object }[] = [];
  await bridge(page, (name, args) => {
    switch (name) {
      case "plugin:reader|restore":
        return account;
      case "plugin:reader|projects":
        return { items: [project], total: 1 };
      case "plugin:reader|tasks":
        return { items: [task], total: 1 };
      case "plugin:reader|task":
        return details(task);
      case "plugin:reader|ai_provider":
        return { data: provider };
      case "plugin:reader|ai_chat":
      case "plugin:reader|ai_task_chat":
        sent.push({ name, args });
        return {
          frames: 'event: text\ndata: {"text":"Summary ready."}\n\nevent: done\ndata: {}\n\n',
        };
      default:
        return blank[name] ?? {};
    }
  });
  const { dialog: taskDialog } = await openEditor(page);
  await taskDialog.getByRole("button", { name: "Ask AI" }).click();
  const dialog = page.getByRole("dialog", { name: "Ask AI" });
  await expect(dialog.getByText(/saved title, status, start date, and due date/)).toBeVisible();
  const prompt = "Summarize the task.";
  await dialog.getByLabel("Prompt").fill(prompt);
  expect(sent).toEqual([]);
  await dialog.getByRole("button", { name: "Send With Task" }).click();
  await expect(dialog.getByRole("region", { name: "Response" })).toHaveText("Summary ready.");
  expect(sent).toEqual([
    {
      name: "plugin:reader|ai_task_chat",
      args: {
        origin,
        owner,
        id: expect.any(String),
        destination: provider.destination,
        model: provider.model,
        sendPrompt: true,
        prompt,
        projectId: project.id,
        taskId: task.id,
        sendTaskData: true,
      },
    },
  ]);
});

test("Android reviews proposed task changes in the normal details editor before saving", async ({
  page,
}) => {
  const writes: object[] = [];
  const sent: object[] = [];
  await bridge(page, (name, args) => {
    switch (name) {
      case "plugin:reader|restore":
        return account;
      case "plugin:reader|projects":
        return { items: [project], total: 1 };
      case "plugin:reader|tasks":
        return { items: [task], total: 1 };
      case "plugin:reader|task":
        return details();
      case "plugin:reader|ai_provider":
        return {
          data: {
            provider: "openai-compatible",
            model: "model",
            destination: "https://assistant.example.com/v1",
          },
        };
      case "plugin:reader|ai_project_privacy":
        expect(args).toEqual({ origin, owner, projectId: project.id });
        return { data: { excluded: false } };
      case "plugin:reader|ai_task_chat":
        sent.push(args);
        return {
          frames: `event: text\ndata: ${JSON.stringify({ text: '{"status":"done"}' })}\n\nevent: done\ndata: {}\n\n`,
        };
      case "plugin:reader|patch":
        writes.push(args);
        return { ...details(), status: "done", revision: "9007199254740994" };
      default:
        return blank[name] ?? {};
    }
  });

  await page.goto("/");
  await page.getByRole("link", { name: /Lisbon/ }).click();
  await page.getByRole("button", { name: /Edit Task Details for Book the train/ }).click();
  const editor = page.getByRole("dialog", { name: "Task Details" });
  await editor.getByRole("button", { name: "Ask AI" }).click();
  const assistant = page.getByRole("dialog", { name: "Ask AI" });
  await assistant.getByLabel("Prompt").fill("Mark this task done.");
  await assistant.getByRole("button", { name: "Draft Changes With Task" }).click();
  await expect(assistant.getByRole("region", { name: "Task Change Draft" })).toContainText("Done");
  expect(sent).toEqual([
    expect.objectContaining({
      origin,
      owner,
      projectId: project.id,
      taskId: task.id,
      sendTaskData: true,
    }),
  ]);
  expect(writes).toEqual([]);
  await assistant.getByRole("button", { name: "Review Task Changes" }).click();
  await expect(assistant).toHaveCount(0);
  await expect(editor.getByRole("combobox", { name: "Status" })).toHaveValue("done");
  await expect(editor.getByRole("combobox", { name: "Priority" })).toHaveValue("medium");
  expect(writes).toEqual([]);
  await editor.getByRole("button", { name: "Save Changes" }).click();
  await expect(editor).toHaveCount(0);
  expect(writes).toEqual([{ ...scope, revision: task.revision, patch: { status: "done" } }]);
});

test("Android shares a loaded saved view through its fixed command after explicit consent", async ({
  page,
}) => {
  const provider = {
    provider: "openai-compatible",
    model: "milestone-model",
    destination: "https://assistant.example.com/v1",
  };
  const sent: { name: string; args: object }[] = [];
  await bridge(page, (name, args) => {
    switch (name) {
      case "plugin:reader|restore":
        return account;
      case "plugin:reader|projects":
        return { items: [project], total: 1 };
      case "plugin:reader|tasks":
        return { items: [task], total: 1 };
      case "plugin:reader|views":
        return savedView(savedTable, "table");
      case "plugin:reader|table":
        return { view: savedTable, items: [tableTask], total: 1 };
      case "plugin:reader|ai_provider":
        return { data: provider };
      case "plugin:reader|ai_chat":
      case "plugin:reader|ai_view_chat":
        sent.push({ name, args });
        return {
          frames: 'event: text\ndata: {"text":"Summary ready."}\n\nevent: done\ndata: {}\n\n',
        };
      default:
        return blank[name] ?? {};
    }
  });
  await page.goto("/");
  await page.getByRole("link", { name: /Lisbon/ }).click();
  const dialog = page.getByRole("dialog", { name: "Ask AI" });
  await openAssistant(page);
  await expect(dialog.getByRole("button", { name: "Send With View" })).toHaveCount(0);
  await dialog.getByRole("button", { name: "Close Ask AI" }).click();
  await page.getByRole("link", { name: savedTable.title, exact: true }).click();
  await openAssistant(page);
  await expect(dialog.getByText(/High Priority’s title, layout, and saved filter/)).toBeVisible();
  await expect(dialog.getByRole("button", { name: "Send With Project" })).toBeVisible();
  const prompt = "Summarize the saved view.";
  await dialog.getByLabel("Prompt").fill(prompt);
  expect(sent).toEqual([]);
  await dialog.getByRole("button", { name: "Send With View" }).click();
  await expect(dialog.getByRole("region", { name: "Response" })).toHaveText("Summary ready.");
  expect(sent).toEqual([
    {
      name: "plugin:reader|ai_view_chat",
      args: {
        origin,
        owner,
        id: expect.any(String),
        destination: provider.destination,
        model: provider.model,
        sendPrompt: true,
        prompt,
        projectId: project.id,
        viewId: savedTable.id,
        sendViewData: true,
      },
    },
  ]);
});

test("Android saves a project's Assistant exclusion through the fixed Reader command", async ({
  page,
}) => {
  let excluded = false;
  const writes: object[] = [];
  await bridge(page, (name, args) => {
    switch (name) {
      case "plugin:reader|restore":
        return account;
      case "plugin:reader|projects":
        return { items: [project], total: 1 };
      case "plugin:reader|tasks":
        return { items: [task], total: 1 };
      case "plugin:reader|ai_provider":
        return {
          data: {
            provider: "openai-compatible",
            model: "local-model",
            destination: "https://assistant.example.com/v1",
          },
        };
      case "plugin:reader|ai_project_privacy":
        if ("excluded" in args) {
          writes.push(args);
          expect(args.excluded).toBe(true);
          excluded = true;
        }
        return { data: { excluded } };
      default:
        return blank[name] ?? {};
    }
  });
  await page.goto("/");
  await page.getByRole("link", { name: /Lisbon/ }).click();
  await openAssistant(page);
  const dialog = page.getByRole("dialog", { name: "Ask AI" });
  await dialog.getByRole("button", { name: "Exclude Project From Ask AI" }).click();
  await expect(dialog.getByRole("button", { name: "Allow Project in Ask AI" })).toBeVisible();
  await expect(dialog.getByRole("button", { name: "Send With Project" })).toHaveCount(0);
  expect(writes).toEqual([{ origin, owner, projectId: project.id, excluded: true }]);
});

test("Android assistant goal and project drafts use the current Quick Add form", async ({
  page,
}) => {
  const goalId = "01994860-38b2-7123-8316-78234be12236";
  const writes: object[] = [];
  const goals: object[] = [];
  await bridge(page, (name, args) => {
    switch (name) {
      case "plugin:reader|restore":
        return account;
      case "plugin:reader|goals":
        return { items: goals, total: goals.length };
      case "plugin:reader|projects":
        return { items: [], total: 0 };
      case "plugin:reader|ai_provider":
        return {
          data: {
            provider: "openai",
            model: "test",
            destination: "https://assistant.example.com/v1",
          },
        };
      case "plugin:reader|ai_chat": {
        expect(args).not.toHaveProperty("goalId");
        expect(args).not.toHaveProperty("projectId");
        const kind = args.prompt.includes("One goal title") ? "Goal" : "Project";
        const text = JSON.stringify({ title: `Draft ${kind}` });
        return {
          frames: `event: text\ndata: ${JSON.stringify({ text })}\n\nevent: done\ndata: {}\n\n`,
        };
      }
      case "plugin:reader|create_goal": {
        writes.push(args);
        goals.push({ id: goalId, title: args.title, color: null });
        return { id: goalId, title: args.title, revision: "1" };
      }
      case "plugin:reader|create_project":
        writes.push(args);
        return {
          id: project.id,
          title: args.title,
          end: null,
          goalId,
          status: "open",
          revision: "1",
        };
      default:
        return blank[name] ?? {};
    }
  });
  await page.goto("/");
  await page.getByRole("link", { name: "All Goals" }).click();
  async function review(kind: "Goal" | "Project") {
    await openAssistant(page);
    const assistant = page.getByRole("dialog", { name: "Ask AI" });
    await assistant.getByLabel("Prompt").fill(`Plan a travel ${kind.toLowerCase()}.`);
    await assistant.getByRole("button", { name: `Draft ${kind} Title` }).click();
    await assistant.getByRole("button", { name: `Review ${kind}` }).click();
    const editor = page.getByRole("dialog", { name: `New ${kind}` });
    await expect(editor.getByLabel(`${kind} Name`)).toHaveValue(`Draft ${kind}`);
    return editor;
  }
  const goalEditor = await review("Goal");
  expect(writes).toEqual([]);
  await goalEditor.getByLabel("Goal Name").fill("Confirmed Goal");
  await goalEditor.getByRole("button", { name: "Create Goal" }).click();
  await expect(page.getByRole("heading", { name: "Confirmed Goal", level: 1 })).toBeAttached();
  const projectEditor = await review("Project");
  expect(writes).toEqual([{ origin, owner, title: "Confirmed Goal" }]);
  await projectEditor.getByLabel("Project Name").fill("Confirmed Project");
  await projectEditor.getByRole("button", { name: "Create Project" }).click();
  await expect(projectEditor).toHaveCount(0);
  expect(writes).toEqual([
    { origin, owner, title: "Confirmed Goal" },
    { origin, owner, goalId, title: "Confirmed Project" },
  ]);
});

test.describe("Android planning screens on a phone", () => {
  test.use({ hasTouch: true, isMobile: true });
  const goal = {
    id: "01994860-38b2-7123-8316-78234be12233",
    title: "Travel",
    color: [15, 118, 110],
  };
  const trip = { ...project, goalId: goal.id };
  const other = { ...project, id: "01994860-38b2-7123-8316-78234be12239", title: "Paint the Hall" };
  const due = { ...task, projectId: project.id, parentTaskId: null, end: "2020-01-02" };
  const session = { origin, owner };
  const patched = { ...details(), status: "done", revision: "9007199254740994" };

  type Reply = (args: Record<string, string>) => unknown;
  async function open(page: Page, replies: Record<string, Reply> = {}) {
    await bridge(page, (name, args) => {
      const command = name.replace("plugin:reader|", "");
      const reply = replies[command];
      if (reply) return reply(args);
      switch (command) {
        case "restore":
          return account;
        case "goals":
          return { items: [goal], total: 1 };
        case "projects":
          return { items: [trip, other], total: 2 };
        case "planning_progress":
          return {
            items: [{ id: trip.id, progress: { done: 9, total: 16 }, overdue: 1 }],
            total: 1,
          };
        case "tasks":
          return { items: [task], total: 1 };
        default:
          throw new Error(name);
      }
    });
    await page.goto("/");
    await expect(page.getByRole("link", { name: /Lisbon/ }).first()).toBeVisible({
      timeout: 15000,
    });
  }

  async function fits(page: Page) {
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(
      true
    );
    expect((await new AxeBuilder({ page }).analyze()).violations).toEqual([]);
  }

  test("shows due tasks, goals and projects on Home and completes a task once", async ({
    page,
  }) => {
    test.setTimeout(60_000);
    let openTasks = [due];
    const writes: object[] = [];
    await open(page, {
      open_tasks: () => ({ items: openTasks, total: openTasks.length }),
      patch: (args) => {
        writes.push(args);
        if (writes.length === 1) return { code: "CONFLICT" };
        openTasks = [];
        return patched;
      },
    });
    const tasks = page.getByRole("region", { name: "Tasks Due" });
    await expect(tasks.getByRole("button", { name: due.title })).toBeVisible();
    await expect(page.getByRole("link", { name: /^Travel/ })).toContainText("1In Progress");
    const card = page.getByRole("link", { name: /^Lisbon At Risk/ });
    await expect(card).toContainText("9/16");
    await fits(page);
    const box = tasks.getByRole("checkbox", { name: `Mark ${due.title} done` });
    await box.tap();
    await expect(page.getByRole("alert")).toContainText("The task changed.");
    await box.tap();
    await expect(tasks).toContainText("No tasks due in this range");
    await expect(page.getByRole("alert")).toHaveCount(0);
    const write = { ...scope, revision: due.revision, patch: { status: "done" } };
    expect(writes).toEqual([write, write]);
  });

  test("ticks goals and projects in the picker and shows them together", async ({ page }) => {
    test.setTimeout(60_000);
    const subtask = { ...due, id: project.id, title: "Compare fares", parentTaskId: due.id };
    await open(page, {
      selected_tasks: (args) => {
        expect(args).toEqual({ ...session, projects: [project.id], offset: 0 });
        return { items: [due, subtask], total: 2 };
      },
    });
    const goals = page.getByRole("button", { name: "Open goals and projects" });
    await goals.tap();
    const picker = page.getByRole("dialog", { name: "Goals and Projects" });
    await expect(picker.getByText("9/16")).toBeVisible();
    await picker.getByRole("checkbox", { name: "Select project Lisbon" }).tap();
    await fits(page);
    await picker.getByRole("button", { name: "Show 1 Project" }).tap();
    const group = page.getByRole("region", { name: "Lisbon" });
    await expect(group.getByRole("checkbox")).toHaveCount(1);
    await expect(group.getByRole("heading", { name: subtask.title })).toBeVisible();
    await fits(page);
    await goals.tap();
    const projectChoice = picker.getByRole("checkbox", { name: "Select project Lisbon" });
    await expect(projectChoice).toBeChecked();
    await projectChoice.tap();
    await expect(picker.getByRole("button", { name: "Done", exact: true })).toBeVisible();
    const goalChoice = picker.getByRole("checkbox", { name: "Select goal Travel" });
    await goalChoice.tap();
    await expect(goalChoice).toBeChecked();
    await picker.getByRole("button", { name: "Show 1 Goal" }).tap();
    await expect(page.getByRole("link", { name: /^Lisbon/ })).toBeVisible();
    await expect(page.getByRole("link", { name: /^Paint/ })).toHaveCount(0);
  });

  test("searches titles by kind, opens a task and follows a project", async ({ page }) => {
    const hit = { id: task.id, title: task.title, revision: task.revision };
    await open(page, {
      search: (args) => {
        if (args.term === "a b c d e f g h i") return { code: "QUERY" };
        expect(args).toEqual({ ...session, term: "lisbon", offset: 0 });
        return {
          items: [
            { ...hit, kind: "task", projectId: project.id },
            { id: project.id, title: project.title, revision: "2", kind: "project" },
          ],
          total: 2,
        };
      },
      task: () => details(),
    });
    await page.getByRole("button", { name: "Search", exact: true }).tap();
    const search = page.getByRole("dialog", { name: "Search" });
    const input = search.getByRole("searchbox");
    await input.fill("a b c d e f g h i");
    await input.press("Enter");
    await expect(search.getByRole("alert")).toContainText("one to eight words");
    await input.fill("lisbon");
    await input.press("Enter");
    const found = search.getByRole("region", { name: "Tasks" }).getByRole("button");
    await expect(found).toHaveText(`${task.title} Lisbon`);
    await expect(search.getByRole("link", { name: /Lisbon/ })).toContainText("Travel · 9/16");
    await fits(page);
    await found.tap();
    const sheet = page.getByRole("dialog", { name: "Task Details" });
    await expect(sheet.getByRole("textbox", { name: "Description" })).toHaveValue(
      "Check the timetable"
    );
    await sheet.getByRole("button", { name: "Cancel" }).tap();
    await page.getByRole("button", { name: "Search", exact: true }).tap();
    await input.fill("lisbon");
    await input.press("Enter");
    await search.getByRole("link", { name: /Lisbon/ }).tap();
    await expect(page.getByRole("heading", { name: "Lisbon", level: 1 })).toBeAttached();
  });

  test("groups project tasks, marks one done from its sheet and goes back", async ({ page }) => {
    test.setTimeout(60_000);
    let current = task;
    const writes: object[] = [];
    await open(page, {
      tasks: () => ({
        items: [current, { ...task, id: due.projectId, title: "Pack", status: "todo" }],
        total: 2,
      }),
      views: () => ({ ...savedView(board, "board"), hidden: 2 }),
      task: () => details(current),
      patch: (args) => {
        writes.push(args);
        current = { ...current, status: "done", revision: patched.revision };
        return patched;
      },
    });
    await page.getByRole("link", { name: /^Lisbon/ }).tap();
    const views = page.getByRole("navigation", { name: "Project Views" });
    await expect(views.getByRole("link")).toHaveText(["Tasks", board.title]);
    await expect(page.getByText("2 more views open only on the web.")).toBeVisible();
    await expect(page.getByRole("link", { name: "Travel" })).toBeVisible();
    const working = page.getByRole("region", { name: "In Progress" });
    await expect(page.getByRole("region", { name: "Todo" })).toContainText("Pack");
    await fits(page);
    await working.getByRole("button", { name: `Edit Task Details for ${task.title}` }).tap();
    const sheet = page.getByRole("dialog", { name: "Task Details" });
    await expect(sheet.getByText("10 Oct")).toBeVisible();
    await fits(page);
    await sheet.getByRole("button", { name: "Mark Done" }).tap();
    await expect(page.getByRole("region", { name: "Done", exact: true })).toContainText(task.title);
    await expect(working).toHaveCount(0);
    expect(writes).toEqual([{ ...scope, revision: task.revision, patch: { status: "done" } }]);
    await page.goBack();
    await expect(page.getByRole("region", { name: "Tasks Due" })).toBeVisible();
  });
});
