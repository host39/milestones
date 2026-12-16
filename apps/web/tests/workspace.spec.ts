import AxeBuilder from "@axe-core/playwright";
import { expect, test } from "@playwright/test";

test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => {
    Object.defineProperty(window, "isTauri", { value: true });
  });
  await page.clock.setFixedTime(new Date("2026-12-14T12:00:00Z"));
});

test("creates a goal, project, view and task and keeps edits after reload", async ({ page }) => {
  await page.goto("/#/goals");
  await page.getByRole("button", { name: "New Goal" }).click();
  await page.getByLabel("Goal Name").fill("Garden");
  await page.getByRole("button", { name: "Create Goal" }).click();
  await expect(page.getByRole("heading", { name: "Garden", exact: true })).toBeVisible();
  await page.getByRole("button", { name: "New Project" }).click();
  await page.getByLabel("Project Name").fill("Raise Beds");
  await page.getByLabel("Template").selectOption("Kanban");
  await page.getByRole("button", { name: "Create Project" }).click();
  await expect(page.getByRole("link", { name: "Board", exact: true })).toHaveAttribute(
    "aria-current",
    "page"
  );
  await page.getByRole("button", { name: "New Task" }).click();
  await page.getByLabel("Task Name").fill("Cut Timber");
  await page.getByRole("button", { name: "Create Task" }).click();
  const details = page.getByRole("complementary", { name: "Task details" });
  await details.getByLabel("Priority for Cut Timber").selectOption("High");
  await details.getByRole("button", { name: "Close task details" }).click();
  await page.getByRole("button", { name: "New View" }).click();
  await page.getByLabel("View Name").fill("Build Schedule");
  await page.getByRole("dialog", { name: "New View" }).getByLabel("Layout").selectOption("Roadmap");
  await page.getByRole("button", { name: "Create View" }).click();
  await expect(page.getByRole("link", { name: "Build Schedule" })).toHaveAttribute(
    "aria-current",
    "page"
  );
  await page.reload();
  await page.getByRole("link", { name: "Plan", exact: true }).click();
  await expect(page.getByLabel("Priority for Cut Timber")).toHaveValue("High");
  await page.getByRole("button", { name: "Cut Timber", exact: true }).click();
  await details.getByRole("button", { name: "Delete task", exact: true }).click();
  await details.getByRole("button", { name: "Confirm task deletion" }).click();
  await expect(page.getByText("No tasks to show")).toBeVisible();
  await page.getByRole("button", { name: "Undo" }).click();
  await expect(page.getByRole("button", { name: "Cut Timber", exact: true })).toBeVisible();
});

test("tracks goal, project, task and leaf subtask completion across views", async ({ page }) => {
  await page.goto("/#/goals");
  await page.getByRole("button", { name: "New Goal" }).click();
  await page.getByLabel("Goal Name").fill("Wellbeing");
  await page.getByRole("button", { name: "Create Goal" }).click();
  const goalPath = page.url();
  const counts = page.locator(".project-header .goal-counts");

  await page.getByRole("button", { name: "New Project" }).click();
  await page.getByLabel("Project Name").fill("Physical Health");
  await page.getByRole("button", { name: "Create Project" }).click();
  const planPath = page.url();
  await page.goto(goalPath);
  await expect(counts).toHaveText("1Open0In Progress0Completed");
  await expect(page.locator(".project-header").getByRole("progressbar")).toHaveCount(0);
  const moveProject = page.getByRole("button", { name: "Move Physical Health", exact: true });
  await moveProject.click();
  await expect(
    page.getByLabel("Move Physical Health to status").getByRole("option", { name: "Done" })
  ).toBeDisabled();

  await page.goto(planPath);
  await page.getByText("Display", { exact: true }).click();
  const status = page.getByLabel("Project Status");
  await expect(status).toHaveValue("Todo");
  await expect(status.getByRole("option", { name: "Done" })).toBeDisabled();
  await page.getByText("Display", { exact: true }).click();

  await page.getByRole("button", { name: "New Task" }).click();
  await page.getByLabel("Task Name").fill("Exercise");
  await page.getByRole("button", { name: "Create Task" }).click();
  const details = page.getByRole("complementary", { name: "Task details" });
  const exercisePath = page.url();
  await expect(details.getByLabel("Start for Exercise")).toHaveValue("");
  await expect(details.getByLabel("Due for Exercise")).toHaveValue("");
  const time = details.getByLabel("Time Tracked (Minutes) for Exercise");
  await expect(time).toHaveValue("");
  await time.fill("35");
  await time.press("Enter");

  await details.getByLabel("New subtask").fill("Take a walk");
  await details.getByRole("button", { name: "Add subtask" }).click();
  await expect(details.getByRole("progressbar", { name: "0 of 1 complete" })).toBeVisible();
  await details.getByRole("checkbox", { name: "Take a walk" }).check();
  await expect(details.getByRole("progressbar", { name: "1 of 1 complete" })).toBeVisible();
  await expect(details.getByLabel("Status for Exercise")).toHaveValue("Todo");
  await details.getByRole("button", { name: "Close task details" }).click();

  await page.getByRole("checkbox", { name: "Mark Exercise done" }).click();
  await expect(page.getByRole("checkbox", { name: "Mark Exercise todo" })).toBeChecked();
  await page.goto(goalPath);
  await expect(counts).toHaveText("0Open0In Progress1Completed");
  const done = page.getByRole("region", { name: "Done", exact: true });
  await expect(done.getByRole("link", { name: "Physical Health" })).toBeVisible();
  await moveProject.press("ArrowLeft");
  await expect(done.getByRole("link", { name: "Physical Health" })).toBeVisible();
  await page.reload();
  await expect(counts).toHaveText("0Open0In Progress1Completed");

  await page.goto(exercisePath);
  await expect(time).toHaveValue("35");
  await expect(details.getByRole("checkbox", { name: "Take a walk" })).toBeChecked();
  await details.getByRole("button", { name: "Close task details" }).click();
  await page.getByText("Display", { exact: true }).click();
  await expect(status).toHaveValue("Done");
  await expect(status).toBeDisabled();
  await page.getByText("Display", { exact: true }).click();

  await page.getByRole("button", { name: "New Task" }).click();
  await page.getByLabel("Task Name").fill("Stretch");
  await page.getByRole("button", { name: "Create Task" }).click();
  const goalLink = page.locator("main").getByRole("link", { name: "Wellbeing", exact: true });
  await goalLink.click();
  await expect(counts).toHaveText("0Open1In Progress0Completed");
  await page.getByRole("button", { name: "Undo", exact: true }).click();
  await expect(counts).toHaveText("0Open0In Progress1Completed");

  await page.goto(planPath);
  await page.getByRole("link", { name: "Board", exact: true }).click();
  await page.getByRole("button", { name: "Move Exercise", exact: true }).press("ArrowLeft");
  await page.getByRole("link", { name: "Roadmap", exact: true }).click();
  await expect(page.getByRole("progressbar", { name: "0 of 1 complete" })).toBeVisible();
  await goalLink.click();
  await page.reload();
  await expect(counts).toHaveText("0Open1In Progress0Completed");

  const active = page.getByRole("region", { name: "In Progress", exact: true });
  await active.getByRole("button", { name: "Add Project" }).click();
  await page.getByLabel("Project Name").fill("Mental Health");
  await page.getByRole("button", { name: "Create Project" }).click();
  await goalLink.click();
  await expect(counts).toHaveText("0Open2In Progress0Completed");
  await expect(done.getByRole("button", { name: "Add Project" })).toHaveCount(0);
});

test("supports the keyboard palette, selection and date editing", async ({ page }) => {
  await page.goto("/#/goals/homelab");
  const selected = page.getByRole("checkbox", { name: "Select project Offsite Backups" });
  await selected.click();
  await expect(selected).toBeChecked();
  await expect(page.getByRole("heading", { name: "1 Project" })).toBeVisible();
  await page.keyboard.press("Control+k");
  const search = page.getByRole("dialog", { name: "Search" });
  await search.getByRole("searchbox").fill("Schedule Nightly");
  await search.getByRole("button", { name: /Schedule Nightly Job/ }).click();
  await expect(page.getByLabel("Task title")).toHaveValue("Schedule Nightly Job");
  await page.keyboard.press("Escape");
  await page.goto("/#/projects/offsite/roadmap");
  await page.getByRole("button", { name: "Change due date for Schedule Nightly Job" }).click();
  await page.getByRole("dialog").getByLabel("Due").fill("2026-12-25");
  await page.getByRole("button", { name: "Save Dates" }).click();
  await expect(
    page.getByRole("button", { name: /Open Schedule Nightly Job.*25 Dec/ })
  ).toBeVisible();
});

test("desktop screens meet automated accessibility checks", async ({ page }) => {
  for (const path of [
    "/",
    "/goals/homelab",
    "/projects/offsite/plan?task=order-drive",
    "/projects/offsite/board",
    "/projects/offsite/roadmap",
  ]) {
    await page.goto(`/#${path}`);
    await expect(page.locator("main")).toBeVisible();
    const results = await new AxeBuilder({ page })
      .withTags(["wcag2a", "wcag2aa", "wcag21aa"])
      .analyze();
    expect(results.violations, path).toEqual([]);
  }
});

test("phone navigation opens the picker, board and task sheet", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/");
  const nav = page.getByRole("navigation", { name: "Mobile navigation" });
  await nav.getByRole("button", { name: "Goals" }).click();
  const picker = page.getByRole("complementary", { name: "Goals and projects" });
  await picker.getByRole("button", { name: "Expand Homelab" }).click();
  await picker.getByRole("link", { name: "Offsite Backups" }).click();
  await page.getByRole("link", { name: "Board", exact: true }).click();
  const column = page.getByRole("region", { name: "Todo", exact: true });
  await column.getByRole("button", { name: /^Test Restore from Offsite Copy/ }).click();
  await expect(page.getByRole("complementary", { name: "Task details" })).toBeVisible();
  const results = await new AxeBuilder({ page })
    .withTags(["wcag2a", "wcag2aa", "wcag21aa"])
    .analyze();
  expect(results.violations).toEqual([]);
});

test("opens account actions from the sidebar menu without hover underlines", async ({ page }) => {
  await page.goto("/#/");
  const sidebar = page.getByRole("complementary", { name: "Goals and projects" });
  await expect(sidebar.getByText("Goals and Projects", { exact: true })).toHaveCount(0);
  const wordmark = sidebar.getByRole("link", { name: "Milestones", exact: true });
  await wordmark.hover();
  await expect(wordmark).toHaveCSS("text-decoration-line", "none");
  await expect(sidebar.getByRole("button", { name: "Settings", exact: true })).toHaveCount(0);
  const menu = sidebar.getByRole("button", { name: "Jane Doe menu" });
  await menu.click();
  await sidebar.getByRole("button", { name: "Settings", exact: true }).click();
  await expect(page.getByRole("dialog", { name: "Settings" })).toBeVisible();
  await page.getByRole("button", { name: "Close Settings" }).click();
  await menu.click();
  await sidebar.getByRole("button", { name: "Help", exact: true }).click();
  await expect(page.getByRole("dialog", { name: "Keyboard Shortcuts" })).toBeVisible();
});

test("drags and reorders tasks on the board with pointer and keyboard", async ({ page }) => {
  await page.goto("/#/projects/offsite/board");
  const todo = page.getByRole("region", { name: "Todo", exact: true });
  const done = page.getByRole("region", { name: "Done", exact: true });
  const task = todo.getByRole("button", { name: /^Test Restore from Offsite Copy/ });
  const source = await task.boundingBox();
  const target = await done.getByRole("heading").boundingBox();
  if (!source || !target) throw new Error("Expected a task and a destination column");
  await page.mouse.move(source.x + source.width / 2, source.y + source.height / 2);
  await page.mouse.down();
  await page.mouse.move(target.x + target.width / 2, target.y + target.height / 2, { steps: 8 });
  await page.mouse.up();
  const moved = done.getByRole("button", { name: /^Test Restore from Offsite Copy/ });
  await expect(moved).toBeVisible();
  await expect(todo.getByRole("button", { name: /^Test Restore from Offsite Copy/ })).toHaveCount(
    0
  );
  const grip = done.getByRole("button", {
    name: "Move Test Restore from Offsite Copy",
    exact: true,
  });
  await grip.focus();
  await grip.press("ArrowDown");
  await expect(done.locator("[data-board-card]").nth(1)).toHaveAttribute(
    "data-board-card",
    "test-restore"
  );
  await page.reload();
  await expect(done.locator("[data-board-card]").nth(1)).toHaveAttribute(
    "data-board-card",
    "test-restore"
  );
  await grip.press("ArrowLeft");
  await expect(
    page
      .getByRole("region", { name: "In Progress", exact: true })
      .getByRole("button", { name: /^Test Restore from Offsite Copy/ })
  ).toBeVisible();
  await page.getByRole("button", { name: "Undo" }).click();
  await expect(moved).toBeVisible();
});

test("moves and resizes Roadmap bars and shares the dates with the table", async ({ page }) => {
  await page.goto("/#/projects/offsite/roadmap");
  const bar = page.getByRole("button", { name: /^Open Schedule Nightly Job/ });
  const start = await bar.boundingBox();
  const track = await page.locator(".timeline-track").first().boundingBox();
  if (!start || !track) throw new Error("Expected a scheduled task bar");
  const day = track.width / 42;
  const y = start.y + start.height / 2;
  const x = start.x + start.width / 2;
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x + 4 * day, y, { steps: 8 });
  await page.mouse.up();
  await expect(bar).toHaveAccessibleName(/18 Dec to 23 Dec/);
  const due = page.getByRole("button", { name: "Change due date for Schedule Nightly Job" });
  const edge = await due.boundingBox();
  if (!edge) throw new Error("Expected a due-date handle");
  await page.mouse.move(edge.x + edge.width / 2, edge.y + edge.height / 2);
  await page.mouse.down();
  await page.mouse.move(edge.x + edge.width / 2 + 2 * day, edge.y + edge.height / 2, { steps: 8 });
  await page.mouse.up();
  await expect(bar).toHaveAccessibleName(/18 Dec to 25 Dec/);
  await bar.press("ArrowRight");
  await expect(bar).toHaveAccessibleName(/19 Dec to 26 Dec/);
  await page.getByRole("link", { name: "Plan", exact: true }).click();
  await expect(page.getByLabel("Due for Schedule Nightly Job")).toHaveValue("2026-12-26");
});
