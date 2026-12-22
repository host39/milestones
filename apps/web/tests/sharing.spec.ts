import AxeBuilder from "@axe-core/playwright";
import type {
  GoalDto,
  InvitationDto,
  MemberDto,
  RoleDto,
  SharedDto,
  TaskDto,
} from "@milestones/contracts";
import { expect, type Page } from "@playwright/test";
import { companion, finished, project, projectUrl, setup, task } from "./fixtures/order";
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

test("the owner invites, changes and removes people", async ({ page }) => {
  await setup(page, "table");
  let members = [member(casey, "Casey Chen", "owner")];
  await page.route(`${projectPath}/members`, (route) => {
    const request = route.request();
    expect(request.headers()["x-milestones-owner"]).toBe(casey);
    if (request.method() === "GET") return route.fulfill(list(members));
    expect(request.headers()["x-milestones-csrf"]).toBe("1");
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

test("an invitation is joined or declined on Home", async ({ page }) => {
  const open: InvitationDto[] = [
    { id: robin, kind: "goal", title: "Garden", owner: "Robin Diaz", role: "editor" },
    { id: companion.id, kind: "project", title: "Attic", owner: "Robin Diaz", role: "viewer" },
  ];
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
  const data: SharedDto = { goals: [], projects: [] };
  await setup(page);
  await page.route("**/web/api/v1/planning/open-tasks?*", (route) =>
    route.fulfill({ headers: { "X-Milestones-Owner": casey }, ...list([]) })
  );
  await page.route("**/web/api/v1/shared", (route) => route.fulfill({ json: { data } }));
  await page.route("**/web/api/v1/invitations", (route) => route.fulfill(list(open)));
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
  const invitations = page.getByRole("region", { name: "Invitations" });
  const garden = invitations.getByRole("listitem").filter({ hasText: "Garden" });
  await expect(garden).toContainText("Robin Diaz shares the goal Garden with you to edit");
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
  await page.goto(table);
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

  await page.getByRole("button", { name: "Roadmap" }).click();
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
  await page.goto(table);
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
  await page.goto("/#/");
  const due = page.getByRole("region", { name: "Tasks Due" });
  await expect(due.getByText(packing.title)).toBeVisible();
  await due.getByRole("checkbox", { name: "Assigned to Me" }).check();
  await expect(due.getByText(packing.title)).toHaveCount(0);
  await expect(due.getByText(passport.title)).toBeVisible();
  await page.reload();
  await expect(due.getByRole("checkbox", { name: "Assigned to Me" })).toBeChecked();
});
