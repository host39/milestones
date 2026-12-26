import AxeBuilder from "@axe-core/playwright";
import type {
  GoalDto,
  InvitationDto,
  MemberDto,
  NotificationDto,
  NotificationSettingsDto,
  RoleDto,
  SharedDto,
  StatusUpdateDto,
  TaskCommentDto,
  TaskDto,
} from "@milestones/contracts";
import { expect, type Page } from "@playwright/test";
import {
  companion,
  finished,
  openPlanning,
  project,
  projectUrl,
  setup,
  task,
} from "./fixtures/order";
import { test } from "./fixtures/test";
import { viewIds } from "./fixtures/views";

const casey = "01994860-38b2-7123-8316-78234be12230";
const robin = "01994860-38b2-7123-8316-78234be12239";
const projectPath = `/web/api/v1/projects/${project.id}`;
const missing = { status: 404, json: { error: "Not found", code: "ENTITY_NOT_FOUND" } };
const list = (items: object[]) => ({ json: { items, total: items.length } });
const table = `${projectUrl}/${viewIds.table}`;

function member(id: string, name: string, role: RoleDto, more: Partial<MemberDto> = {}): MemberDto {
  return {
    id,
    name,
    username: name.split(" ")[0].toLowerCase(),
    role,
    joined: true,
    inherited: false,
    you: id === casey,
    ...more,
  };
}

async function people(page: Page, members: MemberDto[]) {
  await page.route("**/web/api/v1/*/*/members", (route) => route.fulfill(list(members)));
}

/** Robin's project, open to Casey, who is signed in. */
async function sharedWithCasey(page: Page, role: RoleDto) {
  const server = await setup(page, "table");
  await page.route("**/web/api/v1/projects?*", (route) => route.fulfill(list([])));
  const data: SharedDto = {
    goals: [],
    unavailable: [],
    projects: [
      {
        project: { ...project, goalId: "01994860-38b2-7123-8316-78234be12299" },
        owner: "Robin Diaz",
        role,
      },
    ],
  };
  await page.route("**/web/api/v1/shared", (route) => {
    expect(route.request().headers()["x-milestones-owner"]).toBe(casey);
    return route.fulfill({ json: { data } });
  });
  await people(page, [member(robin, "Robin Diaz", "owner"), member(casey, "Casey Chen", role)]);
  return server;
}

test("invalid shared projects leave private work and membership controls usable", async ({
  page,
}) => {
  await setup(page, "table");
  let projects = [
    { ...project, id: task.id, title: "x".repeat(161) },
    { ...project, id: companion.id, start: "2026-04-04", end: "2026-04-01" },
    { ...project, id: finished.id, start: "-000001-01-01" },
    { ...project, id: "01994860-38b2-7123-8316-78234be12297", title: "Healthy shared project" },
  ].map((project) => ({ project, owner: "Robin Diaz", role: "editor" }));
  await page.route("**/web/api/v1/shared", (route) =>
    route.fulfill({ json: { data: { goals: [], projects, unavailable: [] } } })
  );
  await people(page, [member(robin, "Robin Diaz", "owner"), member(casey, "Casey Chen", "editor")]);
  for (const id of [finished.id, companion.id, task.id]) {
    await page.route(`**/web/api/v1/projects/${id}/members/${casey}`, (route) => {
      expect(route.request().method()).toBe("DELETE");
      projects = projects.filter(({ project }) => project.id !== id);
      return route.fulfill({ status: 204 });
    });
  }
  await openPlanning(page, () => page.goto(table));
  const own = page.getByRole("button", { name: task.title, exact: true });
  const healthy = page.getByText("Healthy shared project", { exact: true });
  await expect(own).toBeVisible();
  await expect(healthy).toBeVisible();
  await expect(page.getByText("Couldn’t display 3 items", { exact: false })).toBeVisible();
  const warning = page.getByText("Couldn’t display", { exact: false });
  for (const [id, remaining] of [
    [finished.id, "2 items"],
    [companion.id, "1 item"],
    [task.id, null],
  ] as const) {
    await page
      .getByText(`Shared project from Robin Diaz (${id})`)
      .getByRole("button", { name: "People" })
      .click();
    await page.getByRole("button", { name: "Leave Project" }).click();
    if (remaining) await expect(warning).toContainText(`Couldn’t display ${remaining}`);
    else await expect(warning).toHaveCount(0);
    await expect(own).toBeVisible();
    await expect(healthy).toBeVisible();
  }
});

test("a server-reported unavailable project keeps its leave control and other work", async ({
  page,
}) => {
  await setup(page, "table");
  const directory: SharedDto = {
    goals: [],
    projects: [
      {
        project: { ...project, id: companion.id, title: "Shared Garden" },
        owner: "Robin Diaz",
        role: "viewer",
      },
    ],
    unavailable: [{ kind: "project", id: finished.id, owner: "Robin Diaz", role: "viewer" }],
  };
  await page.route("**/web/api/v1/shared", (route) => route.fulfill({ json: { data: directory } }));
  await people(page, [member(robin, "Robin Diaz", "owner"), member(casey, "Casey Chen", "viewer")]);
  await page.route(`**/web/api/v1/projects/${finished.id}/members/${casey}`, (route) => {
    expect(route.request().method()).toBe("DELETE");
    directory.unavailable = [];
    return route.fulfill({ status: 204 });
  });
  await openPlanning(page, () => page.goto(table));
  const own = page.getByRole("button", { name: task.title, exact: true });
  const neighbor = page.getByText("Shared Garden", { exact: true });
  const unreadable = page.getByText(`Shared project from Robin Diaz (${finished.id})`);
  await expect(own).toBeVisible();
  await expect(neighbor).toBeVisible();
  await expect(page.getByText("Couldn’t display 1 item", { exact: false })).toBeVisible();
  await unreadable.getByRole("button", { name: "People" }).click();
  await page.getByRole("button", { name: "Leave Project" }).click();
  await expect(unreadable).toHaveCount(0);
  await expect(own).toBeVisible();
  await expect(neighbor).toBeVisible();
});

test("private work opens before the shared directory and stays editable through a retry", async ({
  page,
}) => {
  const server = await setup(page, "table");
  const delayed = Promise.withResolvers<void>();
  let recovered = false;
  await page.route("**/web/api/v1/shared", async (route) => {
    if (!recovered) {
      await delayed.promise;
      return route.fulfill({ status: 503 });
    }
    return route.fulfill({
      json: {
        data: {
          goals: [{ goal, owner: "Robin Diaz", role: "viewer" }],
          unavailable: [],
          projects: [
            {
              project: { ...project, id: finished.id, title: "x".repeat(161) },
              owner: "Robin Diaz",
              role: "viewer",
            },
          ],
        },
      },
    });
  });
  await Promise.all([
    page.waitForRequest((request) => request.url().endsWith("/web/api/v1/shared"), {
      timeout: 15000,
    }),
    openPlanning(page, () => page.goto(table)),
  ]);
  const loading = page.getByText("Loading shared goals and projects…");
  await expect(loading).toBeVisible();
  await page.getByRole("button", { name: `Move ${task.title}`, exact: true }).press("ArrowDown");
  await expect.poll(() => server.writes.length).toBe(1);
  delayed.resolve();
  const retry = page.getByRole("button", { name: "Retry Shared Items" });
  await expect(retry).toBeEnabled();
  await expect(page.getByRole("button", { name: "New Task" })).toBeEnabled();
  recovered = true;
  await retry.click();
  await expect(page.getByText(`Shared project from Robin Diaz (${finished.id})`)).toBeVisible();
  await expect(retry).toHaveCount(0);
  await expect(loading).toHaveCount(0);
  await expect(page.locator("[data-task-row] .task-name")).toHaveText([
    companion.title,
    task.title,
    finished.title,
  ]);
});

test("a late shared account mismatch clears private work instead of offering a retry", async ({
  page,
}) => {
  await setup(page, "table");
  const delayed = Promise.withResolvers<void>();
  await page.route("**/web/api/v1/shared", async (route) => {
    await delayed.promise;
    return route.fulfill({
      status: 412,
      json: { error: "Account changed", code: "ACCOUNT_CHANGED" },
    });
  });
  await openPlanning(page, () => page.goto(table));
  const item = page.getByRole("button", { name: task.title, exact: true });
  await expect(item).toBeVisible();
  await page.route("**/web/api/auth/me", (route) => route.fulfill({ status: 401 }));
  delayed.resolve();
  await expect(item).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Retry Shared Items" })).toHaveCount(0);
});

test("a failed shared listing limits comparisons to verified private selections", async ({
  page,
}) => {
  await setup(page, "table");
  await page.route("**/web/api/v1/shared", (route) => route.fulfill({ status: 503 }));
  await page.route("**/web/api/v1/planning/tasks?*", (route) => {
    expect(new URL(route.request().url()).searchParams.get("projectIds")).toBe(project.id);
    return route.fulfill(list([task]));
  });
  await Promise.all([
    page.waitForResponse(
      (response) =>
        response.ok() && new URL(response.url()).pathname === "/web/api/v1/planning/tasks",
      { timeout: 15000 }
    ),
    page.goto(`/#/selection?projectIds=${project.id},${companion.id}&mode=tasks`),
  ]);
  await expect(page.getByText(task.title)).toBeVisible();
  await expect(page.getByRole("button", { name: "Retry Shared Items" })).toBeEnabled();
});

test("ambiguous shared IDs neither replace private roles nor hide other projects", async ({
  page,
}) => {
  await setup(page, "table");
  const shared = (id: string, title: string) => ({
    project: { ...project, id, title },
    owner: "Robin Diaz",
    role: "viewer",
  });
  await page.route("**/web/api/v1/shared", (route) =>
    route.fulfill({
      json: {
        data: {
          goals: [],
          unavailable: [],
          projects: [
            shared(project.id, "Duplicate private ID"),
            shared(companion.id, "First duplicate"),
            shared(companion.id, "Second duplicate"),
            shared(finished.id, "Camping"),
          ],
        },
      },
    })
  );
  await Promise.all([
    page.waitForResponse(
      (response) => response.ok() && response.url().endsWith("/web/api/v1/shared"),
      { timeout: 15000 }
    ),
    page.goto(table),
  ]);
  await expect(page.getByText("Couldn’t display 3 items", { exact: false })).toBeVisible();
  await expect(page.getByText("Camping", { exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: "Edit Project" })).toBeEnabled();
  await expect(page.getByRole("button", { name: task.title, exact: true })).toBeVisible();
});

test("a known key under a different name waits for the owner's confirmation", async ({ page }) => {
  await setup(page, "table");
  let attempts = 0;
  let invited = false;
  const code = "12345 67890 12345 67890 12345 67890";
  await page.route(`${projectPath}/members`, (route) => {
    if (route.request().method() === "GET") {
      const members = [member(casey, "Casey Chen", "owner")];
      if (invited) members.push(member(robin, "Robin Diaz", "viewer", { joined: false }));
      return route.fulfill(list(members));
    }
    attempts++;
    expect(route.request().postDataJSON().account).toBe("robin");
    const key = {
      account: robin,
      code,
      own: "11111 22222 33333 44444 55555 66666",
      standing: "verified",
      contact: { name: "robin", saved: "morgan" },
    };
    const confirmation = route.request().headers()["x-confirmed-contact"];
    if (confirmation !== undefined) {
      expect(route.request().headers()["x-milestones-ui-test-device"]).toBe("1");
      expect(JSON.parse(confirmation)).toEqual([robin, code, key.contact]);
      invited = true;
      return route.fulfill({ status: 204 });
    }
    return route.fulfill({
      status: 409,
      json: { error: "Check who will have access.", code: "KEY_CONFIRM", details: { key } },
    });
  });
  await openPlanning(page, () => page.goto(table));
  await page.getByRole("button", { name: "Share", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Share Lisbon" });
  await expect(dialog.getByText("@casey")).toBeVisible();
  await dialog.getByLabel("Invite by Username or Email").fill("robin");
  await dialog.getByRole("button", { name: "Invite" }).click();
  await expect(dialog.getByText("Saved as morgan")).toBeVisible();
  await expect(dialog.getByText(code)).toBeVisible();
  await expect(dialog.getByText(robin)).toBeVisible();
  await expect(dialog.getByLabel("Invite by Username or Email")).toBeDisabled();
  await expect(dialog.getByLabel("What they can do")).toBeDisabled();
  await expect(dialog.getByRole("alert")).toContainText("differs");
  await dialog.getByRole("button", { name: "Confirm and Continue" }).click();
  await expect(dialog.getByLabel("We Compared the Codes")).toBeFocused();
  await dialog.getByRole("button", { name: "Not Now" }).click();
  await expect(dialog.getByText(code)).toHaveCount(0);
  expect(attempts).toBe(1);

  await dialog.getByRole("button", { name: "Invite" }).click();
  await dialog.getByLabel("We Compared the Codes").check();
  expect(attempts).toBe(2);
  expect(invited).toBe(false);
  await dialog.getByRole("button", { name: "Confirm and Continue" }).click();
  await expect(dialog.getByText("Invited")).toBeVisible();
  await expect(dialog.getByText(code)).toHaveCount(0);
  expect(attempts).toBe(3);
});

test("the owner invites, changes and removes people", async ({ page }) => {
  await setup(page, "table");
  let members = [member(casey, "Casey Chen", "owner")];
  await page.route(`${projectPath}/members`, (route) => {
    const request = route.request();
    expect(request.headers()["x-milestones-owner"]).toBe(casey);
    if (request.method() === "GET") return route.fulfill(list(members));
    expect(request.headers()["x-milestones-csrf"]).toBeUndefined();
    const { account, role } = request.postDataJSON();
    if (account === "nobody")
      return route.fulfill({
        status: 422,
        json: { error: "No account has this name.", code: "ACCOUNT_NOT_FOUND" },
      });
    members = [...members, member(robin, account, role, { joined: false, username: null })];
    return route.fulfill({ status: 204 });
  });
  await page.route(`${projectPath}/members/${robin}`, (route) => {
    const request = route.request();
    if (request.method() === "DELETE") members = members.slice(0, 1);
    else members = [members[0], { ...members[1], ...request.postDataJSON() }];
    return route.fulfill({ status: 204 });
  });
  await page.goto(table);
  await page.getByRole("button", { name: "Share", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Share Lisbon" });
  const rows = dialog.getByRole("list", { name: "People" }).getByRole("listitem");
  await expect(rows).toHaveCount(1);

  const account = dialog.getByLabel("Invite by Username or Email");
  await account.fill("nobody");
  await dialog.getByRole("button", { name: "Invite" }).click();
  await expect(dialog.getByRole("alert")).toHaveText("No account has this name.");
  await expect(account).toHaveValue("nobody");

  await account.fill("robin");
  await dialog.getByLabel("What they can do").selectOption("viewer");
  await dialog.getByRole("button", { name: "Invite" }).click();
  await expect(rows).toHaveCount(2);
  await expect(rows.nth(1)).toContainText("Invited");
  await expect(account).toHaveValue("");
  const role = dialog.getByLabel("What robin can do");
  await expect(role).toHaveValue("viewer");
  await role.selectOption("editor");
  await expect(role).toHaveValue("editor");
  await expect(role).toBeEnabled();
  const { violations } = await new AxeBuilder({ page }).include("dialog").analyze();
  expect(violations).toEqual([]);
  await dialog.getByRole("button", { name: "Remove robin" }).click();
  await expect(rows).toHaveCount(1);
});

const goal: GoalDto = {
  id: "01994860-38b2-7123-8316-78234be12298",
  title: "Garden",
  description: "",
  icon: "",
  color: null,
  order: 0,
  revision: "1",
  createdAt: project.createdAt,
  updatedAt: project.updatedAt,
};
test("the owner removes inherited and direct project access separately", async ({ page }) => {
  await setup(page, "table");
  await page.route("**/web/api/v1/goals?*", (route) => route.fulfill(list([goal])));
  await page.route("**/web/api/v1/projects?*", (route) => {
    const archived = new URL(route.request().url()).searchParams.get("archived") === "true";
    return route.fulfill(list(archived ? [] : [{ ...project, goalId: goal.id }]));
  });
  let members = [
    member(casey, "Casey Chen", "owner"),
    member(robin, "Robin Diaz", "viewer"),
    member(robin, "Robin Diaz", "editor", { inherited: true }),
  ];
  await page.route(`${projectPath}/members`, (route) => route.fulfill(list(members)));
  await page.route(`/web/api/v1/goals/${goal.id}/members/${robin}`, (route) => {
    expect(route.request().method()).toBe("DELETE");
    members = members.filter((person) => !person.inherited);
    return route.fulfill({ status: 204 });
  });
  await page.route(`${projectPath}/members/${robin}`, (route) => {
    expect(route.request().method()).toBe("DELETE");
    members = members.filter((person) => person.id !== robin || person.inherited);
    return route.fulfill({ status: 204 });
  });
  await page.goto(table);
  await page.getByRole("button", { name: "Share", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Share Lisbon" });
  const rows = dialog.getByRole("list", { name: "People" }).getByRole("listitem");
  await expect(rows).toHaveCount(3);
  await expect(rows.filter({ hasText: "Through the Goal" })).toContainText("Can Edit");
  await dialog.getByRole("button", { name: "Remove Robin Diaz from Goal Garden" }).click();
  await expect(dialog.getByText(/every project in it/)).toBeVisible();
  await dialog.getByRole("button", { name: "Remove from Goal", exact: true }).click();
  await expect(rows).toHaveCount(2);
  await expect(dialog.getByLabel("What Robin Diaz can do")).toHaveValue("viewer");
  await dialog.getByRole("button", { name: "Remove Robin Diaz", exact: true }).click();
  await expect(rows).toHaveCount(1);
});

test("an invitation is joined or declined on Home", async ({ page }) => {
  const open: InvitationDto[] = [
    {
      id: robin,
      kind: "goal",
      title: "Garden",
      owner: "Robin Diaz",
      ownerUsername: "robin",
      savedName: "Local-only name",
      role: "editor",
    },
    { id: companion.id, kind: "project", title: "Attic", owner: "Robin Diaz", role: "viewer" },
  ];
  const data: SharedDto = { goals: [], projects: [], unavailable: [] };
  await setup(page);
  await page.route("**/web/api/v1/planning/open-tasks?*", (route) =>
    route.fulfill({ headers: { "X-Milestones-Owner": casey }, ...list([]) })
  );
  await page.route("**/web/api/v1/shared", (route) => route.fulfill({ json: { data } }));
  await page.route("**/web/api/v1/invitations", (route) => {
    expect(route.request().headers()["x-milestones-ui-test-device"]).toBe("1");
    return route.fulfill(list(open));
  });
  await page.route(`**/web/api/v1/invitations/${robin}/accept`, (route) => {
    expect(route.request().method()).toBe("POST");
    open.shift();
    data.goals.push({ goal, owner: "Robin Diaz", role: "editor" });
    return route.fulfill({ status: 204 });
  });
  await page.route(`**/web/api/v1/invitations/${companion.id}`, (route) => {
    expect(route.request().method()).toBe("DELETE");
    open.pop();
    return route.fulfill({ status: 204 });
  });
  await page.goto("/#/");
  await expect(page.getByRole("button", { name: "Casey Chen menu" })).toBeVisible({
    timeout: 15_000,
  });
  const invitations = page.getByRole("region", { name: "Invitations" });
  const garden = invitations.getByRole("listitem").filter({ hasText: "Garden" });
  await expect(garden).toContainText(
    "Robin Diaz @robin (saved as Local-only name) shares the goal Garden with you to edit"
  );
  await expect(invitations.getByRole("listitem").filter({ hasText: "Attic" })).not.toContainText(
    "Local-only name"
  );
  await garden.getByRole("button", { name: "Join" }).click();
  await expect(garden).toHaveCount(0);
  await expect(page.locator(".home-goals").getByText("Garden")).toBeVisible();
  await invitations.getByRole("button", { name: "Decline" }).click();
  await expect(invitations).toHaveCount(0);

  await page.locator(".home-goals").getByText("Garden").click();
  await expect(page.getByText("Shared by Robin Diaz")).toBeVisible();
  await expect(page.getByRole("button", { name: "Edit Goal" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "New Project" })).toHaveCount(0);
});

test("a viewer reads everything, changes nothing and can leave", async ({ page }) => {
  await sharedWithCasey(page, "viewer");
  let left = false;
  await page.route(`${projectPath}/members/${casey}`, (route) => {
    expect(route.request().method()).toBe("DELETE");
    left = true;
    return route.fulfill({ status: 204 });
  });
  await page.goto(table);
  await expect(page.getByText("Shared by Robin Diaz")).toBeVisible();
  for (const name of ["New Task", "Edit Project", "New View", "Add Task", "Select Tasks", "Share"])
    await expect(page.getByRole("button", { name, exact: true })).toHaveCount(0);
  await expect(page.getByRole("button", { name: /Edit Status for/ })).toHaveCount(0);

  await page.getByRole("button", { name: task.title, exact: true }).click();
  const editor = page.getByRole("dialog", { name: "Task Details" });
  await expect(editor.getByLabel("Task title")).toHaveValue(task.title);
  await expect(editor.getByLabel("Task title")).toBeDisabled();
  await expect(editor.getByRole("checkbox", { name: "Robin Diaz" })).toBeDisabled();
  for (const name of ["Save Changes", "Delete Task", "Custom Fields"])
    await expect(editor.getByRole("button", { name })).toHaveCount(0);
  await editor.getByRole("button", { name: "Close", exact: true }).click();

  await page.getByRole("button", { name: "People" }).click();
  const dialog = page.getByRole("dialog", { name: "People" });
  await expect(dialog.getByRole("listitem")).toHaveCount(2);
  await expect(dialog.getByRole("button", { name: "Invite" })).toHaveCount(0);
  await expect(dialog.getByRole("button", { name: /^Remove/ })).toHaveCount(0);
  await dialog.getByRole("button", { name: "Leave Project" }).click();
  await expect(page).toHaveURL(/#\/$/);
  expect(left).toBe(true);
});

test("an editor assigns a task and never reaches the project's settings", async ({ page }) => {
  await sharedWithCasey(page, "editor");
  let current: TaskDto = task;
  await page.route(`${projectPath}/views/*/tasks?*`, (route) =>
    route.fulfill({
      ...list([current, companion]),
      headers: { "X-View-Revision": "9007199254740993" },
    })
  );
  await page.route(`${projectPath}/tasks/${task.id}/assignees`, (route) => {
    const request = route.request();
    expect(request.method()).toBe("PUT");
    expect(request.headers()["if-match"]).toBe(`"${current.revision}"`);
    current = {
      ...current,
      assignees: request.postDataJSON().accountIds,
      revision: String(Number(current.revision) + 1),
    };
    return route.fulfill({ json: { data: current } });
  });
  await Promise.all([
    page.waitForResponse(
      (response) => response.ok() && response.url().endsWith("/web/api/v1/shared"),
      { timeout: 15000 }
    ),
    page.goto(table),
  ]);
  await expect(page.getByRole("button", { name: "New Task" })).toBeVisible();
  for (const name of ["Edit Project", "New View"])
    await expect(page.getByRole("button", { name })).toHaveCount(0);

  await page.getByRole("button", { name: task.title, exact: true }).click();
  const editor = page.getByRole("dialog", { name: "Task Details" });
  const choice = editor.getByRole("group", { name: "Assignees" });
  await choice.getByRole("checkbox", { name: "Robin Diaz" }).click();
  await expect(choice.getByRole("checkbox", { name: "Robin Diaz" })).toBeEnabled();
  await choice.getByRole("checkbox", { name: "Casey Chen" }).click();
  await expect(choice.getByRole("checkbox", { name: "Casey Chen" })).toBeEnabled();
  await editor.getByRole("button", { name: "Cancel" }).click();
  await expect(page.getByText("Assigned to Robin Diaz, Casey Chen")).toHaveCount(1);
  expect(current.assignees).toEqual([robin, casey]);
});

test("a project nobody shares shows no assignees", async ({ page }) => {
  await setup(page, "table");
  await people(page, [member(casey, "Casey Chen", "owner")]);
  await page.goto(table);
  await page.getByRole("button", { name: task.title, exact: true }).click();
  const editor = page.getByRole("dialog", { name: "Task Details" });
  await expect(editor.getByRole("button", { name: "Save Changes" })).toBeVisible();
  await expect(editor.getByRole("group", { name: "Assignees" })).toHaveCount(0);
});

test("a project that is no longer shared cannot be found", async ({ page }) => {
  await setup(page, "table");
  await page.route("**/web/api/v1/projects?*", (route) => route.fulfill(list([])));
  await page.route(`${projectPath}/members`, (route) => route.fulfill(missing));
  await page.goto(table);
  await expect(page.getByText("This item could not be found")).toBeVisible();
});

/** What the browser calls today. Test dates are relative to it. */
async function dates(page: Page) {
  await page.clock.setFixedTime(new Date("2026-12-23T12:00:00Z"));
}

const packing: TaskDto = { ...task, title: "Pack bags", estimate: 8, assignees: [robin] };
const passport: TaskDto = {
  ...companion,
  title: "Renew passport",
  estimate: 3,
  end: "2026-12-20",
  assignees: [robin, casey],
};

test("a view shows the tasks of one person", async ({ page }) => {
  await sharedWithCasey(page, "editor");
  const filters: (string | null)[] = [];
  await page.route(`${projectPath}/views/*/tasks?*`, (route) => {
    const filter = new URL(route.request().url()).searchParams.get("filter");
    filters.push(filter);
    return route.fulfill({
      ...list(filter ? [packing] : [packing, companion]),
      headers: { "X-View-Revision": "9007199254740993" },
    });
  });
  await page.goto(table);
  await expect(page.getByRole("button", { name: companion.title, exact: true })).toBeVisible();
  const person = page.getByRole("combobox", { name: "Assignee" });
  await person.selectOption("Robin Diaz");
  await expect(page.getByRole("button", { name: companion.title, exact: true })).toHaveCount(0);
  await expect.poll(() => filters.at(-1)).toBe("assignee:robin");
  await person.selectOption("Me");
  await expect.poll(() => filters.at(-1)).toBe("assignee:@me");
  await person.selectOption("Everyone");
  await expect(page.getByRole("button", { name: companion.title, exact: true })).toBeVisible();
});

test("Workload shows what each person works on", async ({ page }) => {
  test.setTimeout(60_000);
  await dates(page);
  await sharedWithCasey(page, "editor");
  const child: TaskDto = {
    ...task,
    id: "01994860-38b2-7123-8316-78234be12240",
    parentTaskId: task.id,
    title: "Buy a suitcase",
    estimate: 5,
    assignees: [casey],
  };
  const booked: TaskDto = { ...finished, updatedAt: "2026-12-22T00:00:00Z", assignees: [casey] };
  const loose: TaskDto = {
    ...task,
    id: "01994860-38b2-7123-8316-78234be12241",
    title: "Ask about tours",
  };
  await page.route("**/web/api/v1/planning/tasks?*", (route) =>
    route.fulfill(
      list([{ ...packing, start: "2026-12-21", end: "2026-12-30" }, child, passport, booked, loose])
    )
  );
  await page.goto(table);
  await page.getByRole("link", { name: "Workload" }).click();
  await expect(page.getByRole("button", { name: "People" })).toHaveAttribute(
    "aria-pressed",
    "true"
  );

  await expect(page.getByRole("heading", { level: 1, name: project.title })).toBeVisible();

  // Eight points over eight days, five of them this week, plus half of the overdue three.
  const planned = page.getByRole("table");
  const cells = (name: string) => planned.getByRole("row", { name }).getByRole("cell");
  await expect(cells("Robin Diaz")).toHaveText(["2", "6.5", "3", "0", "0", "0", "0"]);
  // The estimate of a task already covers its subtasks.
  await expect(cells("Casey Chen")).toHaveText(["2", "1.5", "0", "0", "0", "0", "0"]);
  await expect(cells("Unassigned")).toHaveText(["1", "0", "0", "0", "0", "0", "0"]);

  const work = page.getByRole("region", { name: "Casey Chen" });
  await expect(work.getByRole("list", { name: "Overdue" })).toContainText(passport.title);
  await expect(work.getByRole("list", { name: "Up Next" })).toContainText(child.title);
  await expect(work.getByRole("list", { name: "Recently Done" })).toContainText(booked.title);
  await expect(page.getByRole("region", { name: "Unassigned" })).toContainText(loose.title);
  const { violations } = await new AxeBuilder({ page }).include("main").analyze();
  expect(violations).toEqual([]);

  const person = page.getByRole("combobox", { name: "Assignee" });
  await person.selectOption("Robin Diaz");
  await expect(work).toHaveCount(0);

  const roadmap = page.getByRole("button", { name: "Roadmap" });
  await roadmap.click();
  await expect(roadmap).toHaveAttribute("aria-pressed", "true");
  await expect(page.getByText(packing.title)).toBeVisible();
  await expect(page.getByText(loose.title)).toHaveCount(0);
  await person.selectOption("Everyone");
  await page.getByRole("combobox", { name: "Group Roadmap By" }).selectOption("Assignee");
  await expect(page.getByRole("heading", { level: 3 })).toHaveText(["Robin Diaz", "Casey Chen"]);
});

test("nothing about people shows until someone else joined", async ({ page }) => {
  await setup(page, "table");
  await people(page, [
    member(casey, "Casey Chen", "owner"),
    member(robin, "robin", "editor", { joined: false, username: null }),
  ]);
  await page.route("**/web/api/v1/planning/tasks?*", (route) => route.fulfill(list([task])));
  await openPlanning(page, () => page.goto(table));
  await expect(page.getByRole("button", { name: task.title, exact: true })).toBeVisible();
  await expect(page.getByRole("combobox", { name: "Assignee" })).toHaveCount(0);
  await expect(page.getByRole("link", { name: "Workload" })).toHaveCount(0);
  await page.goto(`/#/selection?projectIds=${project.id}&mode=tasks&layout=people`);
  await expect(page.getByText(task.title)).toBeVisible();
  await expect(page.getByRole("button", { name: "People" })).toHaveCount(0);
});

test("Home shows only the tasks assigned to the account", async ({ page }) => {
  await sharedWithCasey(page, "editor");
  await page.route("**/web/api/v1/planning/open-tasks?*", (route) => {
    const mine = new URL(route.request().url()).searchParams.get("assignedToMe") === "true";
    return route.fulfill({
      headers: { "X-Milestones-Owner": casey },
      ...list(mine ? [passport] : [passport, { ...packing, end: "2026-12-21" }]),
    });
  });
  await dates(page);
  const taskRead = () =>
    page.waitForResponse(
      (response) =>
        response.ok() && new URL(response.url()).pathname === "/web/api/v1/planning/open-tasks",
      { timeout: 15000 }
    );
  await Promise.all([taskRead(), page.goto("/#/")]);
  const due = page.getByRole("region", { name: "Tasks Due" });
  await expect(due.getByText(packing.title)).toBeVisible();
  await due.getByRole("checkbox", { name: "Assigned to Me" }).check();
  await expect(due.getByText(packing.title)).toHaveCount(0);
  await expect(due.getByText(passport.title)).toBeVisible();
  await Promise.all([taskRead(), page.reload()]);
  await expect(due.getByRole("checkbox", { name: "Assigned to Me" })).toBeChecked();
});

test("the inbox lists what happened, keeps what is read and mutes a project", async ({ page }) => {
  test.setTimeout(60_000);
  await sharedWithCasey(page, "editor");
  const notification: NotificationDto = {
    id: "01994860-38b2-7123-8316-78234be12250",
    kind: "assigned",
    actor: "Robin Diaz",
    actorUsername: "robin",
    projectId: project.id,
    projectTitle: project.title,
    taskId: task.id,
    taskTitle: task.title,
    read: false,
    createdAt: "2026-12-22T10:00:00Z",
  };
  let items: NotificationDto[] = [
    notification,
    { ...notification, id: "01994860-38b2-7123-8316-78234be12251", kind: "commented", actor: null },
  ];
  await page.route("**/web/api/v1/notifications?*", (route) => {
    expect(route.request().headers()["x-milestones-owner"]).toBe(casey);
    const unread = new URL(route.request().url()).searchParams.has("unread");
    return route.fulfill(list(unread ? items.filter((item) => !item.read) : items));
  });
  await page.route("**/web/api/v1/notifications/*", (route) => {
    const request = route.request();
    const id = request.url().split("/").at(-1);
    items = items.map((item) =>
      id === "read"
        ? { ...item, read: true }
        : item.id === id
          ? { ...item, ...request.postDataJSON() }
          : item
    );
    return route.fulfill({ status: 204 });
  });
  let settings: NotificationSettingsDto = {
    assigned: true,
    mentioned: true,
    commented: true,
    mutedProjects: [],
  };
  await page.route("**/web/api/v1/notification-settings", (route) => {
    if (route.request().method() === "GET") return route.fulfill({ json: { data: settings } });
    settings = route.request().postDataJSON();
    return route.fulfill({ status: 204 });
  });
  await page.goto(table);
  await page.getByRole("button", { name: "Inbox 2" }).click();
  const inbox = page.getByRole("dialog", { name: "Inbox" });
  const rows = inbox.getByRole("list", { name: "Notifications" }).getByRole("listitem");
  await expect(rows.nth(0)).toContainText(`Robin Diaz @robin assigned you to ${task.title}`);
  await expect(rows.nth(1)).toContainText(`Someone commented on ${task.title}`);
  await rows
    .nth(0)
    .getByRole("button", { name: `Mark ${task.title} read` })
    .click();
  await expect(
    rows.nth(0).getByRole("button", { name: `Mark ${task.title} unread` })
  ).toBeEnabled();
  await inbox.getByText("Tell Me When").click();
  await inbox.getByLabel("Someone comments on my tasks").click();
  await expect(inbox.getByLabel("Someone comments on my tasks")).not.toBeChecked();
  expect(settings.commented).toBe(false);
  const { violations } = await new AxeBuilder({ page }).include("dialog").analyze();
  expect(violations).toEqual([]);
  await inbox.getByRole("button", { name: "Close Inbox" }).click();
  await expect(page.getByRole("button", { name: "Inbox 1" })).toBeVisible();

  await page.getByRole("button", { name: "Inbox 1" }).click();
  await inbox.getByRole("button", { name: "Mark All Read" }).click();
  await expect(inbox.getByRole("button", { name: "Mark All Read" })).toBeDisabled();
  await rows.nth(0).getByRole("link", { name: task.title }).click();
  await expect(page).toHaveURL(new RegExp(`#/tasks/${task.id}$`));

  await page.goto(table);
  await page.getByRole("button", { name: "People" }).click();
  await page.getByLabel("Mute notifications from this project").click();
  await expect.poll(() => settings.mutedProjects).toEqual([project.id]);
});

test("nobody who works alone sees an inbox", async ({ page }) => {
  await setup(page, "table");
  await openPlanning(page, () => page.goto(table));
  await expect(page.getByRole("button", { name: task.title, exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: /^Inbox/ })).toHaveCount(0);
});

test("authors can remove an unreadable comment without losing other comments or drafts", async ({
  page,
}) => {
  await sharedWithCasey(page, "editor");
  const thread = `${projectPath}/tasks/${task.id}/comments`;
  const posted = {
    id: finished.id,
    authorId: robin,
    authorName: "Robin Diaz",
    body: "Ready for review",
    createdAt: "2026-12-22T09:00:00Z",
  };
  const comments = [posted, { ...posted, id: companion.id, authorId: casey, body: "\uFEFF" }];
  await page.route(`${thread}?*`, (route) => route.fulfill(list(comments)));
  await page.route(`${thread}/${companion.id}`, (route) => {
    expect(route.request().method()).toBe("DELETE");
    expect(route.request().headers()["x-milestones-owner"]).toBe(casey);
    comments.pop();
    return route.fulfill({ status: 204 });
  });
  await page.goto(table);
  await page.getByRole("button", { name: task.title, exact: true }).click();
  const editor = page.getByRole("dialog", { name: "Task Details" });
  await editor.getByText("Comments", { exact: true }).click();
  const field = editor.getByLabel("Comment", { exact: true });
  await field.fill("Work in progress");
  await editor.getByRole("button", { name: "Delete Comment" }).click();
  await editor.getByRole("button", { name: "Confirm Delete" }).click();
  await expect.poll(() => comments.length).toBe(1);
  await expect(editor.getByText(posted.body)).toBeVisible();
  await expect(editor.getByText(/Couldn’t display/)).toHaveCount(0);
  await expect(editor.getByRole("button", { name: "Delete Comment" })).toHaveCount(0);
  await expect(field).toHaveValue("Work in progress");
});

test("editors can copy only their draft when a task leaves the project", async ({ page }) => {
  await sharedWithCasey(page, "editor");
  let posts = 0;
  const prior: TaskCommentDto = {
    id: companion.id,
    authorId: robin,
    authorName: "Robin Diaz",
    body: "Prior conversation",
    createdAt: "2026-12-22T09:00:00Z",
  };
  await page.route(`${projectPath}/tasks/${task.id}/comments*`, (route) => {
    if (route.request().method() === "GET") return route.fulfill(list([prior]));
    posts += 1;
    return route.fulfill(missing);
  });
  await page.goto(table);
  await page.getByRole("button", { name: task.title, exact: true }).click();
  const editor = page.getByRole("dialog", { name: "Task Details" });
  const header = editor.getByText("Comments", { exact: true });
  await header.click();
  await expect(editor.getByText(prior.body)).toBeVisible();
  const draft = "My update for @robin\nKeep this line too.";
  await editor.getByLabel("Comment", { exact: true }).fill(draft);
  await editor.getByRole("button", { name: "Post Comment" }).click();
  await expect(editor.getByText("This task is no longer available to edit.")).toBeVisible();
  await expect(editor.getByText(prior.body)).toHaveCount(0);
  await expect(editor.getByRole("button", { name: "Post Comment" })).toHaveCount(0);
  await expect(editor.getByRole("button", { name: "Save Changes" })).toBeDisabled();
  const recovery = editor.getByLabel("Unsaved comment");
  await expect(recovery).toHaveValue(draft);
  await expect(recovery).not.toBeEditable();
  await header.click();
  await header.click();
  await editor.getByRole("button", { name: "Select Comment Text" }).click();
  await expect(recovery).toBeFocused();
  expect(
    await recovery.evaluate((area: HTMLTextAreaElement) =>
      area.value.slice(area.selectionStart, area.selectionEnd)
    )
  ).toBe(draft);
  await editor.getByRole("button", { name: "Cancel" }).click();
  await page.getByRole("button", { name: task.title, exact: true }).click();
  await header.click();
  await expect(editor.getByLabel("Comment", { exact: true })).toHaveValue("");
  expect(posts).toBe(1);
});

test("typing @ suggests people, and a mention links to their work", async ({ page }) => {
  await sharedWithCasey(page, "editor");
  let comments: TaskCommentDto[] = [
    {
      id: companion.id,
      authorId: robin,
      authorName: "Robin Diaz",
      body: "\uFEFF",
      createdAt: "2026-12-22T09:00:00Z",
    },
  ];
  await page.route(`${projectPath}/tasks/${task.id}/comments*`, (route) => {
    const request = route.request();
    if (request.method() === "GET") return route.fulfill(list(comments));
    const comment: TaskCommentDto = {
      id: "01994860-38b2-7123-8316-78234be12260",
      authorId: casey,
      authorName: "Casey Chen",
      body: request.postDataJSON().body,
      createdAt: "2026-12-22T10:00:00Z",
    };
    comments = [comment];
    return route.fulfill({ status: 201, json: { data: comment } });
  });
  await page.goto(table);
  await page.getByRole("button", { name: task.title, exact: true }).click();
  const editor = page.getByRole("dialog", { name: "Task Details" });
  await editor.getByText("Comments", { exact: true }).click();
  await expect(editor.getByText("Couldn’t display 1 comment on this page.")).toBeVisible();
  const field = editor.getByLabel("Comment", { exact: true });
  await field.pressSequentially("Ask @r");
  const suggestions = editor.getByRole("group", { name: "Mention" });
  await suggestions.getByRole("button", { name: "Robin Diaz @robin" }).click();
  await expect(field).toHaveValue("Ask @robin ");
  await expect(field).toBeFocused();
  await expect(suggestions).toHaveCount(0);
  await field.pressSequentially("or mail me@robin");
  await expect(suggestions).toHaveCount(0);
  await editor.getByRole("button", { name: "Post Comment" }).click();
  const thread = editor.getByRole("region", { name: "Task comments" });
  await expect(thread.getByRole("listitem")).toContainText("Ask @robin or mail me@robin");
  await expect(thread.getByRole("link")).toHaveCount(1);
  await expect(thread.getByRole("link", { name: "@robin" })).toHaveAttribute(
    "href",
    `#/selection?projectIds=${project.id}&mode=tasks&layout=people&person=${robin}`
  );
});

const update: StatusUpdateDto = {
  id: "01994860-38b2-7123-8316-78234be12270",
  kind: "project",
  itemId: project.id,
  authorId: robin,
  authorName: "Robin Diaz",
  state: "offTrack",
  note: "Waiting for **the visa**",
  start: null,
  target: "2026-12-30",
  createdAt: "2026-12-21T10:00:00Z",
  editedAt: null,
};

async function statusUpdates(page: Page, initial: StatusUpdateDto[]) {
  let items = initial;
  await page.route("**/web/api/v1/status-updates", (route) =>
    route.fulfill(list(items.slice(0, 1)))
  );
  await page.route(`${projectPath}/status-updates?*`, (route) => route.fulfill(list(items)));
  await page.route(`${projectPath}/status-updates`, (route) => {
    const data: StatusUpdateDto = {
      ...update,
      ...route.request().postDataJSON(),
      id: "01994860-38b2-7123-8316-78234be12271",
      authorId: casey,
      authorName: "Casey Chen",
    };
    items = [data, ...items];
    return route.fulfill({ status: 201, json: { data } });
  });
  await page.route(`${projectPath}/status-updates/*`, (route) => {
    const request = route.request();
    const id = request.url().split("/").at(-1);
    items =
      request.method() === "DELETE"
        ? items.filter((item) => item.id !== id)
        : items.map((item) =>
            item.id === id
              ? { ...item, ...request.postDataJSON(), editedAt: "2026-12-22T11:00:00Z" }
              : item
          );
    return route.fulfill({ status: 204 });
  });
}

test("an editor says how a project is going and changes only their own words", async ({ page }) => {
  test.setTimeout(60_000);
  await sharedWithCasey(page, "editor");
  await statusUpdates(page, [update]);
  await Promise.all([
    page.waitForResponse(
      (response) => response.ok() && response.url().endsWith("/web/api/v1/status-updates"),
      { timeout: 15000 }
    ),
    page.goto(table),
  ]);
  const header = page.locator(".project-progress");
  await expect(header).toContainText("Off Track");
  await page.getByRole("button", { name: "Updates" }).click();
  const dialog = page.getByRole("dialog", { name: "Status Updates" });
  const rows = dialog.getByRole("list", { name: "Updates" }).locator(":scope > li");
  await expect(rows).toHaveCount(1);
  await expect(rows.locator("strong", { hasText: "the visa" })).toBeVisible();
  await expect(rows.getByText("Target 30 Dec")).toBeVisible();
  await expect(rows.getByRole("button")).toHaveCount(0);

  await dialog.getByRole("combobox", { name: "Status" }).selectOption("At Risk");
  await dialog.getByLabel("Start").fill("2026-12-30");
  await dialog.getByLabel("Target").fill("2026-12-29");
  await expect(dialog.getByRole("button", { name: "Post Update" })).toBeDisabled();
  await dialog.getByLabel("Start").fill("");
  await dialog.getByLabel("Note").fill("Visa is here");
  await dialog.getByRole("button", { name: "Post Update" }).click();
  await expect(rows).toHaveCount(2);
  await expect(dialog.getByLabel("Note")).toHaveValue("");

  await rows.nth(0).getByRole("button", { name: "Edit Update" }).click();
  await dialog.getByRole("combobox", { name: "Status" }).selectOption("On Track");
  await dialog.getByRole("button", { name: "Save Update" }).click();
  await expect(rows.nth(0)).toContainText("Edited");
  await expect(dialog.getByRole("button", { name: "Post Update" })).toBeEnabled();
  const { violations } = await new AxeBuilder({ page }).include("dialog").analyze();
  expect(violations).toEqual([]);
  await dialog.getByRole("button", { name: "Close Status Updates" }).click();
  await expect(header).toContainText("On Track");
  await expect(header).not.toContainText("Off Track");
});

test("a viewer reads status updates, and the owner can delete any of them", async ({ page }) => {
  await sharedWithCasey(page, "viewer");
  await statusUpdates(page, [update]);
  await page.goto(table);
  await page.getByRole("button", { name: "Updates" }).click();
  const dialog = page.getByRole("dialog", { name: "Status Updates" });
  await expect(dialog.getByText("Off Track")).toBeVisible();
  await expect(dialog.getByRole("button", { name: /Update$/ })).toHaveCount(0);

  await page.unroute("**/web/api/v1/shared");
  await setup(page, "table");
  await page.reload();
  await page.getByRole("button", { name: "Updates" }).click();
  await dialog.getByRole("button", { name: "Delete Update" }).click();
  await expect(dialog.getByText("No updates yet")).toBeVisible();
});

test.describe("phone", () => {
  test.use({ viewport: { width: 390, height: 844 } });

  test("the buttons of a dialog stay in it", async ({ page }) => {
    await setup(page, "table");
    await statusUpdates(page, [update]);
    await page.goto(table);
    for (const [open, submit] of [
      ["Share", "Invite"],
      ["Updates", "Post Update"],
    ]) {
      await page.getByRole("button", { name: open, exact: true }).click();
      const button = page.getByRole("dialog").getByRole("button", { name: submit });
      await expect(button).toHaveCSS("position", "static");
      await page.getByRole("button", { name: /^Close/ }).click();
    }
  });
});
